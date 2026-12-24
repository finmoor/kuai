//! 定时任务的收场规则（[`crate::tasks::Task::rules`]）：等人回答等多久、额度用完了怎么办、没成的再跑
//! 几次，和自动回答。
//!
//! 自动回答只照用户逐条写明的来，拿不准的一律等人。命令先照 shell 的写法拆成几段（[`split`]），每段都有
//! 规则允许才允许：不然 `npm install*` 会放过 `npm install x && rm -rf ~`。不知道命令交给哪个 shell，
//! 几种 shell 读法不一样的写法都算拆不清。
//!
//! 「拒绝」不看先后，对上一条就是拒绝；它换个写法也得认得（[`Part`]）。这些都只看命令本身：脚本、解释器
//! （`python -c`、`awk`）里做什么看不到，允许它就是允许它做的一切。

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

/// 最多重试几次
pub const TIMES: u32 = 10;
/// 时限、间隔最多几秒（30 天）
const LONGEST: u64 = 30 * 24 * 3600;
/// 到时限前这么多秒再提醒一次
const LEAD: u64 = 600;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// 等人回答最多几秒，到了结束这次；0 是一直等
    #[serde(default, skip_serializing_if = "is_zero")]
    pub wait: u64,
    /// 额度用完时
    #[serde(default, skip_serializing_if = "is_default")]
    pub quota: Quota,
    /// 没成的再跑几次；没有是不重试
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// 自动回答：先看「拒绝」的，其余自上而下，第一条对上的算
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Rule>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// 额度用完时怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quota {
    /// 等重置后接着跑
    #[default]
    Wait,
    /// 结束这次
    Stop,
}

/// 启动失败、运行前的步骤失败、运行失败、已超时的，隔 `every` 秒再跑一次，最多 `times` 次。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    pub times: u32,
    #[serde(default)]
    pub every: u64,
}

/// 时长照写的单位说：「2 小时」「90 分钟」「3 天」。
pub fn span(seconds: u64) -> String {
    match seconds {
        n if n > 0 && n.is_multiple_of(86400) => tf!("{n} 天", n = n / 86400),
        n if n > 0 && n.is_multiple_of(3600) => tf!("{n} 小时", n = n / 3600),
        n if n > 0 && n.is_multiple_of(60) => tf!("{n} 分钟", n = n / 60),
        n => tf!("{n} 秒", n),
    }
}

/// 一条自动回答。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub on: On,
    /// `*` 是任意字，别的照字面。命令、文件、网址要对上整句，提问是包含
    pub r#match: String,
    pub r#do: Do,
    /// [`Do::Reply`] 回的话；[`Do::Deny`] 拒绝以后对它说的（空着用 [`refusal`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// 拒绝以后对程序说的：不说的话各家都停在那里等人。
pub fn refusal() -> &'static str {
    tr("该操作已被拒绝。请不要执行，继续完成其余工作")
}

/// 问的是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum On {
    /// 运行命令
    Command,
    /// 修改文件
    Edit,
    /// 访问网址
    Web,
    /// 提问
    Question,
}

impl On {
    pub const ALL: [On; 4] = [On::Command, On::Edit, On::Web, On::Question];

    pub fn id(self) -> &'static str {
        match self {
            On::Command => "command",
            On::Edit => "edit",
            On::Web => "web",
            On::Question => "question",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            On::Command => tr("运行命令"),
            On::Edit => tr("修改文件"),
            On::Web => tr("访问网址"),
            On::Question => tr("提问"),
        }
    }

    /// 能怎么答。
    pub fn answers(self) -> &'static [Do] {
        match self {
            On::Question => &[Do::First, Do::Reply],
            _ => &[Do::Allow, Do::Deny],
        }
    }
}

/// 怎么答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Do {
    /// 允许这一次
    Allow,
    Deny,
    /// 选第一项
    First,
    /// 回一句话；和某个选项一样的就是选它
    Reply,
}

impl Do {
    pub const ALL: [Do; 4] = [Do::Allow, Do::Deny, Do::First, Do::Reply];

    pub fn id(self) -> &'static str {
        match self {
            Do::Allow => "allow",
            Do::Deny => "deny",
            Do::First => "first",
            Do::Reply => "reply",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Do::Allow => tr("允许"),
            Do::Deny => tr("拒绝"),
            Do::First => tr("选择第一项"),
            Do::Reply => tr("回复文字"),
        }
    }
}

/// 自动回答了的一次，记在运行记录里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    /// 1970 年以来的秒数
    pub at: u64,
    pub on: On,
    /// 问的什么：命令、文件（几个的一行一个）、网址、问的话
    pub asked: String,
    pub r#do: Do,
    /// 提问的：选的哪一项、回的什么话。几个问题的一行一个
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 照的哪几条，那时的样子。命令拆成几段的可能不止一条
    pub rules: Vec<Rule>,
}

impl Answered {
    /// 一次运行最多记这么多条，多的去掉早的
    pub const KEPT: usize = 100;
    /// `asked` 最多这么多字
    const ASKED: usize = 500;

    pub fn new(at: u64, on: On, asked: &str, r#do: Do, rules: Vec<Rule>) -> Answered {
        let mut text: String = asked.trim().chars().take(Self::ASKED).collect();
        if asked.trim().chars().nth(Self::ASKED).is_some() {
            text.push('…');
        }
        Answered {
            at,
            on,
            asked: text,
            r#do,
            text: String::new(),
            rules,
        }
    }
}

impl Rules {
    /// 到时限前多久再提醒一次（秒）：10 分钟，时限不到 20 分钟的过半时。
    pub fn lead(&self) -> u64 {
        match self.wait >= 2 * LEAD {
            true => LEAD,
            false => self.wait / 2,
        }
    }

    /// 填得对不对；去掉两头的空白。
    pub fn check(&mut self) -> Result<(), String> {
        if self.wait > LONGEST {
            return Err(tr("等待时限最多 30 天").to_string());
        }
        if self.retry.is_some_and(|retry| retry.times == 0) {
            self.retry = None;
        }
        if let Some(retry) = &self.retry {
            if retry.times > TIMES {
                return Err(tf!("最多重试 {n} 次", n = TIMES.to_string()));
            }
            if retry.every > LONGEST {
                return Err(tr("重试间隔最多 30 天").to_string());
            }
        }
        for rule in &mut self.answers {
            rule.r#match = rule.r#match.trim().to_string();
            rule.text = rule.text.trim().to_string();
            rule.check()?;
        }
        Ok(())
    }
}

impl Rule {
    fn check(&mut self) -> Result<(), String> {
        if self.r#match.is_empty() {
            return Err(tr("请填写自动回答的匹配内容").to_string());
        }
        if !self.on.answers().contains(&self.r#do) {
            return Err(tf!(
                "「{on}」不能自动回答「{what}」",
                on = self.on.label(),
                what = self.r#do.label()
            ));
        }
        match self.r#do {
            Do::Reply if self.text.is_empty() => {
                return Err(tr("请填写自动回复的内容").to_string());
            }
            Do::Reply | Do::Deny => {}
            _ => self.text.clear(),
        }
        // 对着归一过的路径比，写着 `..` 的永远对不上
        let climbs = (self.r#match.split(['/', '\\'])).any(|part| part == "..");
        if self.on == On::Edit && climbs {
            return Err(tr("文件的匹配内容不能包含 ..").to_string());
        }
        // 拆开以后一段一段地比，这样的永远对不上
        let joined = || split(&self.r#match, false).is_some_and(|parts| parts.len() > 1);
        if self.on == On::Command
            && self.r#do == Do::Allow
            && self.r#match.contains('*')
            && joined()
        {
            return Err(tr("命令按 ;、&&、| 拆开后逐段匹配，请为每一段分别添加规则").to_string());
        }
        Ok(())
    }

    /// 一句话：「运行命令 npm test* → 允许」。
    pub fn line(&self) -> String {
        let what = match self.r#do {
            Do::Reply => tf!("回复「{text}」", text = self.text.as_str()),
            other => other.label().to_string(),
        };
        format!("{} {} → {what}", self.on.label(), self.r#match)
    }
}

/// 判断出来的：允许还是拒绝，照的第几条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub allow: bool,
    pub by: Vec<usize>,
}

/// 几样东西各自找规则。有一样对上「拒绝」的就是拒绝，不看先后；没有的，每样都要有规则允许，不然等人。
fn judge<T>(
    rules: &[Rule],
    on: On,
    parts: &[T],
    denies: impl Fn(&Rule, &T) -> bool,
    allows: impl Fn(&Rule, &T) -> bool,
) -> Option<Judged> {
    let find = |what: Do, fits: &dyn Fn(&Rule, &T) -> bool, part: &T| {
        (rules.iter()).position(|rule| rule.on == on && rule.r#do == what && fits(rule, part))
    };
    let add = |by: &mut Vec<usize>, at: usize| {
        if !by.contains(&at) {
            by.push(at);
        }
    };
    let mut by = Vec::new();
    for at in (parts.iter()).filter_map(|part| find(Do::Deny, &denies, part)) {
        add(&mut by, at);
    }
    if !by.is_empty() {
        return Some(Judged { allow: false, by });
    }
    for part in parts {
        add(&mut by, find(Do::Allow, &allows, part)?);
    }
    (!parts.is_empty()).then_some(Judged { allow: true, by })
}

/// `*` 是任意字（换行也算），别的照字面，要对上整句。
fn fits(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    t = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

// ---------- 命令 ----------

/// 要运行 `line`：都有规则的是 Some。`windows`：这台主机是 Windows（命令可能交给 PowerShell、cmd）。
pub fn command(rules: &[Rule], line: &str, windows: bool) -> Option<Judged> {
    let line = line.trim();
    let find = |what: Do, fits: &dyn Fn(&str) -> bool| {
        (rules.iter()).position(|rule| {
            rule.on == On::Command && rule.r#do == what && fits(rule.r#match.as_str())
        })
    };
    // 整条对上「拒绝」的，拆不拆得清都拒绝
    let whole = tight(line);
    if let Some(at) = find(Do::Deny, &|pattern| covers(&tight(pattern), &whole)) {
        return Some(Judged {
            allow: false,
            by: vec![at],
        });
    }
    // 一字不差地写明了的，不用拆
    let exact = find(Do::Allow, &|pattern| {
        !pattern.contains('*') && pattern == line
    });
    let exact = exact.map(|at| Judged {
        allow: true,
        by: vec![at],
    });
    let Some(parts) = split(line, windows) else {
        return exact;
    };
    let denies: Vec<String> = (rules.iter())
        .filter(|rule| rule.on == On::Command && rule.r#do == Do::Deny)
        .map(|rule| tight(&rule.r#match))
        .collect();
    let parts: Vec<Part> = (parts.iter())
        .map(|part| Part::new(part, &denies, windows))
        .collect();
    judge(
        rules,
        On::Command,
        &parts,
        |rule, part| part.denied(&tight(&rule.r#match)),
        |rule, part| part.allowed(&tight(&rule.r#match)),
    )
    .or(exact)
}

/// 命令、规则都是 [`tight`] 的。结尾是「空格加 `*`」的，后面什么都没有也算：`rm *` 管得到 `rm`。
fn covers(pattern: &str, text: &str) -> bool {
    fits(pattern, text) || (pattern.strip_suffix(" *")).is_some_and(|bare| fits(bare, text))
}

/// 引号外面连着的空白收成一个空格。
fn tight(text: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    for c in text.trim().chars() {
        match (c, quote) {
            ('\'' | '"', None) => quote = Some(c),
            (c, Some(open)) if c == open => quote = None,
            (' ' | '\t', None) => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// shell 的关键字：真正的命令在它们后面。
const KEYWORDS: &[&str] = &["do", "then", "else", "elif", "if", "while", "until", "!"];

/// 后面跟着别的命令的程序：到底运行了什么不好说。
const CARRIERS: &[&str] = &[
    "sudo",
    "doas",
    "su",
    "pkexec",
    "runuser",
    "env",
    "xargs",
    "sh",
    "bash",
    "dash",
    "zsh",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "busybox",
    "cmd",
    "powershell",
    "pwsh",
    "wsl",
    "ssh",
    "eval",
    "exec",
    "source",
    ".",
    "command",
    "builtin",
    "coproc",
    "alias",
    "hash",
    "enable",
    "trap",
    "flock",
    "runas",
    "systemd-run",
    "nohup",
    "time",
    "timeout",
    "nice",
    "ionice",
    "taskset",
    "stdbuf",
    "setsid",
    "chroot",
    "nsenter",
    "unshare",
    "strace",
    "watch",
    "parallel",
    "script",
    "expect",
    "tmux",
    "screen",
    "at",
    "batch",
    "crontab",
    "start",
    "call",
    "forfiles",
    "conhost",
    "schtasks",
    "wmic",
    "iex",
    "icm",
    "saps",
    "sal",
    "nal",
    "%",
    "foreach",
    "foreach-object",
    "set-alias",
    "new-alias",
    "invoke-expression",
    "invoke-command",
    "start-process",
];

/// 上面这些里 `/` 开头的是选项的，cmd 里能写成 `start/b x`；别的（`script/build`）是目录里的程序。
const SLASHED: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "runas",
    "at",
    "start",
    "call",
    "forfiles",
    "conhost",
    "schtasks",
    "wmic",
];

/// 参数里接着写另一条命令的程序（空着的是哪个子命令都算）：平常是正经用途，里面写着「拒绝」的命令才要等人。
const RUNNERS: &[(&str, &[&str])] = &[
    ("npx", &[]),
    ("pnpx", &[]),
    ("bunx", &[]),
    ("uvx", &[]),
    ("cross-env", &[]),
    ("dotenv", &[]),
    ("nix-shell", &[]),
    ("npm", &["exec", "x"]),
    ("pnpm", &["exec", "dlx"]),
    ("yarn", &["exec", "dlx"]),
    ("bun", &["x"]),
    ("uv", &["run"]),
    ("poetry", &["run"]),
    ("pipenv", &["run"]),
    ("conda", &["run"]),
    ("bundle", &["exec"]),
    ("mise", &["exec", "x"]),
    ("direnv", &["exec"]),
    ("nix", &["develop", "shell", "run"]),
    ("docker", &["exec", "run", "compose"]),
    ("podman", &["exec", "run", "compose"]),
    ("kubectl", &["exec", "run"]),
];

/// 参数里能写另一条命令、能写进文件的程序，和是哪几个选项（怎么算是它见 [`is_option`]）。`git` 的另算（[`git`]）。
const SIDE: &[(&[&str], &[&str])] = &[
    (
        &["find"],
        &[
            "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf",
            "-fls",
        ],
    ),
    (&["fd", "fdfind"], &["-x", "-X", "--exec", "--exec-batch"]),
    (&["rg"], &["--pre", "--hostname-bin"]),
    (&["sort"], &["-o", "--output", "--compress-program"]),
    (
        &["tar"],
        &[
            "-I",
            "-F",
            "--to-command",
            "--checkpoint-action",
            "--use-compress-program",
            "--info-script",
            "--new-volume-script",
            "--rsh-command",
            "--rmt-command",
        ],
    ),
    (
        &["go"],
        &[
            "-exec",
            "-toolexec",
            "-vettool",
            "--exec",
            "--toolexec",
            "--vettool",
        ],
    ),
    (&["cargo"], &["--config"]),
    (&["npm", "pnpm"], &["--script-shell"]),
    (&["rsync"], &["-e", "--rsh", "--rsync-path"]),
    (&["scp", "sftp"], &["-S", "-o"]),
];

/// bash 的这几个会算数组下标：写在单引号里的 `$(…)` 也运行。
const SUBSCRIPTS: &[&str] = &[
    "test",
    "[",
    "[[",
    "printf",
    "read",
    "let",
    "declare",
    "typeset",
    "local",
    "export",
    "readonly",
    "unset",
    "mapfile",
    "readarray",
    "wait",
];

/// PowerShell、cmd 里是同一回事的命令。
const ALIASES: &[&[&str]] = &[
    &["remove-item", "ri", "rm", "rmdir", "rd", "del", "erase"],
    &["move-item", "mi", "mv", "move"],
    &["copy-item", "cpi", "cp", "copy"],
    &["rename-item", "rni", "ren", "rename"],
    &["set-content", "sc"],
    &["stop-process", "spps", "kill", "taskkill"],
    &["invoke-webrequest", "iwr", "curl", "wget"],
    &["invoke-restmethod", "irm"],
];

/// 命令里的一段。
///
/// 照「允许」的规则看时只认字面。照「拒绝」的看时换个写法也认（`/usr/bin/git push`、`git -C app push`、
/// `then git push`）：准是它的就是拒绝；像是它的（`npm --prefix app publish`、`git $X`）等人。
struct Part {
    /// 照字面的，开头的 `do`、`then` 去掉了
    text: String,
    readings: Vec<Reading>,
}

/// 照哪家 shell 的读法拆成词。
#[derive(Clone, Copy, PartialEq)]
enum Shell {
    Bash,
    Power,
    Cmd,
}

impl Shell {
    /// 一段拆成的词，引号、转义去掉，引号里的空格不拆。
    fn words(self, text: &str) -> Vec<String> {
        match self {
            Shell::Bash => words(text, true),
            Shell::Power => words(text, false),
            Shell::Cmd => cmd_words(text),
        }
    }
}

/// 一段照一种读法拆成的词，引号、转义都去掉了。
struct Reading {
    shell: Shell,
    words: Vec<String>,
    /// 带 `*` 的「允许」要把到这个词为止都写明才算：真正运行的、要写的文件在那里，或者像是「拒绝」的
    upto: Option<usize>,
}

impl Part {
    /// `denies`：「拒绝」的那几条，[`tight`] 过。
    fn new(part: &str, denies: &[String], windows: bool) -> Part {
        let (mut text, mut asks) = (part, false);
        while let Some((word, rest)) = text.split_once(' ') {
            let word = word.to_lowercase();
            if !KEYWORDS.contains(&word.as_str()) {
                break;
            }
            (text, asks) = (rest, word == "if");
        }
        let shells: &[Shell] = match windows {
            true => &[Shell::Bash, Shell::Power, Shell::Cmd],
            false => &[Shell::Bash],
        };
        let readings = (shells.iter()).map(|&shell| {
            let words = shell.words(text);
            let hidden = asks && cmd_condition(&words)
                || valued(text)
                // `if/i a==b del x`
                || shell == Shell::Cmd && words.first().is_some_and(|word| name(word) == "if");
            let mut upto = match windows && hidden {
                true => Some(usize::MAX),
                false => risk(&words, shell, windows),
            };
            for deny in denies {
                upto = upto.max(Lead::new(deny, shell).within(&words, shell, windows));
            }
            Reading { shell, words, upto }
        });
        Part {
            readings: readings.collect(),
            text: text.to_string(),
        }
    }

    fn denied(&self, pattern: &str) -> bool {
        covers(pattern, &self.text)
            || (self.readings.iter()).any(|reading| {
                let pattern = named(&reading.shell.words(pattern));
                (plain(&reading.words).iter()).any(|text| covers(&pattern, text))
            })
    }

    fn allowed(&self, pattern: &str) -> bool {
        covers(pattern, &self.text)
            && (!pattern.contains('*')
                || (self.readings.iter()).all(|reading| {
                    let full = Lead::new(pattern, reading.shell).full();
                    reading.upto.is_none_or(|at| at < full)
                }))
    }
}

/// 一段拆成的词，引号去掉，引号里的空格不拆。`escapes`：反斜杠是转义。
fn words(text: &str, escapes: bool) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let last = out.last_mut().expect("至少有一个");
        match (c, quote) {
            ('\'' | '"', None) => quote = Some(c),
            (c, Some(open)) if c == open => quote = None,
            (' ', None) => out.push(String::new()),
            ('\\', None) if escapes => last.extend(chars.next()),
            _ => last.push(c),
        }
    }
    out.retain(|word| !word.is_empty());
    out
}

/// cmd 自带的命令。
const INTERNAL: &[&str] = &[
    "assoc", "break", "call", "cd", "chdir", "cls", "color", "copy", "date", "del", "dir", "dpath",
    "echo", "endlocal", "erase", "exit", "for", "ftype", "goto", "if", "keys", "md", "mkdir",
    "mklink", "move", "path", "pause", "popd", "prompt", "pushd", "rd", "rem", "ren", "rename",
    "rmdir", "set", "setlocal", "shift", "start", "time", "title", "type", "ver", "verify", "vol",
];

/// 照 cmd 的读法拆成的词：开头的 `@`、`,`、`=` 跳过，`^` 去掉，命令名后面可以紧跟着参数（`ipconfig/all`、
/// `del/q x`、`rd=x`），连着写的几个选项（`/s/q`）拆开。
fn cmd_words(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = false;
    let mut chars = (text.trim_start_matches([' ', '@', ',', ';', '='])).chars();
    while let Some(c) = chars.next() {
        let first = out.len() == 1;
        let own = INTERNAL.contains(&out[0].to_lowercase().as_str());
        let word = out.last_mut().expect("至少有一个");
        // `./x` 在 cmd 里运行不了
        let dots = [".", ".."].contains(&word.split('/').next().unwrap_or_default());
        match c {
            '"' => quote = !quote,
            _ if quote => word.push(c),
            '^' => match chars.next() {
                Some(' ') => out.push(String::new()),
                next => word.extend(next),
            },
            ' ' => out.push(String::new()),
            ',' | ';' | '=' if first || own => out.push(String::new()),
            '/' if first && !dots && !word.is_empty() || !first && word.starts_with('/') => {
                out.push("/".into())
            }
            '.' | '\\' | ':' | '+' | '[' | ']' | '(' if first && own => out.push(c.into()),
            _ => word.push(c),
        }
    }
    out.retain(|word| !word.is_empty());
    out
}

/// 程序的名字：去掉目录、`.exe`，写成小写。
fn name(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.trim_start_matches('@').to_lowercase();
    ([".exe", ".cmd", ".bat", ".com", ".ps1"].iter())
        .find_map(|end| name.strip_suffix(end))
        .filter(|name| !name.is_empty())
        .map_or(name.clone(), String::from)
}

/// 前面设的环境变量（`PATH=… npm test`）。
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_+$:".contains(c))
    })
}

/// 变量、cmd 的转义：是什么要等 shell 换过才知道。
fn vague(word: &str, windows: bool) -> bool {
    let escaped = |(at, _): (usize, &str)| {
        (word[at + 1..].chars().next()).is_some_and(|next| next.is_ascii_alphabetic())
    };
    word.contains('$') || windows && word.match_indices('^').any(escaped)
}

/// PowerShell 把长的横线也当 `-`。
fn dashed(word: &str) -> bool {
    word.starts_with(['-', '\u{2013}', '\u{2014}', '\u{2015}'])
}

/// cmd 的 `if exist x del y`：条件后面接着就是命令。
fn cmd_condition(words: &[String]) -> bool {
    let first = words.first().map(|word| word.to_lowercase());
    match first.as_deref() {
        Some("not" | "exist" | "defined" | "errorlevel" | "cmdextversion" | "/i") => true,
        Some("[" | "[[" | "test") => false,
        _ => words.iter().any(|word| word.contains("==")),
    }
}

/// PowerShell 里引号开头的是一个值，不是命令；后面紧跟着 `.a=X` 这样的就把 X 运行了。
fn valued(text: &str) -> bool {
    let quoted = ['"', '\''].iter().find_map(|open| {
        let (_, after) = text.strip_prefix(*open)?.split_once(*open)?;
        Some(!after.is_empty() && !after.starts_with(' '))
    });
    quoted.unwrap_or(false)
}

/// 只把程序写成名字（规则里的可能带 `*`）。
fn named(words: &[String]) -> String {
    let mut words = words.to_vec();
    if let Some(program) = words.first_mut() {
        *program = match program.strip_suffix('*') {
            Some(start) if !start.contains('*') => format!("{}*", name(start)),
            _ if program.contains('*') => program.to_lowercase(),
            _ => name(program),
        };
    }
    words.join(" ")
}

/// 照「拒绝」的规则比的几种写法：去掉前面设的环境变量；`git` 自己的选项去掉和不去掉的都比。
fn plain(words: &[String]) -> Vec<String> {
    let start = words.iter().take_while(|word| assigns(word)).count();
    let words = &words[start..];
    let mut out = vec![named(words)];
    if let Some((program, args)) = words.split_first()
        && name(program) == "git"
    {
        let own = git_options(args);
        if own > 0 {
            out.push(format!("git {}", args[own..].join(" ")));
        }
    }
    out
}

/// 规则开头写明了的几个词。
struct Lead {
    words: Vec<String>,
    /// 最后一个没写全：`npm test*` 的 `test`
    open: bool,
    /// 第一个 `*` 起的；没有 `*` 是 None
    rest: Option<String>,
}

impl Lead {
    fn new(pattern: &str, shell: Shell) -> Lead {
        let star = pattern.find('*');
        let head = &pattern[..star.unwrap_or(pattern.len())];
        Lead {
            words: shell.words(head),
            open: star.is_some() && !head.is_empty() && !head.ends_with(' '),
            rest: star.map(|at| pattern[at..].to_string()),
        }
    }

    /// 写全了的有几个。
    fn full(&self) -> usize {
        self.words.len().saturating_sub(usize::from(self.open))
    }

    /// 一段里有没有像这条命令的，回对到第几个词。只替别人运行命令的（[`RUNNERS`]）往后找。
    fn within(&self, words: &[String], shell: Shell, windows: bool) -> Option<usize> {
        let start = words.iter().take_while(|word| assigns(word)).count();
        let like = |words: &[String]| self.like(words, shell, windows);
        let own = like(&words[start..]).map(|at| start + at);
        let program = words.get(start).map(|program| name(program));
        let runs = (RUNNERS.iter()).any(|(runner, subs)| {
            program.as_deref() == Some(runner)
                && (subs.is_empty()
                    || words[start + 1..]
                        .iter()
                        .any(|word| subs.contains(&word.as_str())))
        });
        let inner = (start + 1..words.len())
            .rev()
            .filter(|_| runs)
            .find_map(|from| {
                let quoted = || {
                    let inside = shell.words(&words[from]);
                    inside.len() > 1 && like(&inside).is_some()
                };
                (like(&words[from..]).map(|at| from + at)).or_else(|| quoted().then_some(from))
            });
        own.max(inner)
    }

    /// `words` 像不像这条命令，回对到第几个词。隔着选项（和它的值）、写成变量的都算，Windows 上大小写
    /// 不一样的、别名也算；选项写在哪、几个连写的拆开写都一样。
    fn like(&self, words: &[String], shell: Shell, windows: bool) -> Option<usize> {
        let rest = self.rest.as_ref()?;
        let (program, more) = self.words.split_first()?;
        let (first, args) = words.split_first()?;
        let (rule, first) = (name(program), name(first));
        let alias = |one: &str| windows && ALIASES.iter().any(|group| group.contains(&one));
        let same = first == rule
            || self.open && more.is_empty() && first.starts_with(&rule)
            || windows
                && (ALIASES.iter())
                    .any(|group| group.contains(&rule.as_str()) && group.contains(&first.as_str()));
        if !same || !fits(rest, &args.join(" ")) {
            return None;
        }
        let own = if first == "git" { git_options(args) } else { 0 };
        let args = &args[own..];
        if more.is_empty() {
            return Some(0);
        }
        // PowerShell 的参数不分大小写，别的程序的选项分
        let cmdlet = windows && (rule.contains('-') || alias(&rule));
        let equal = |want: &str, word: &str, open: bool| {
            let fits = |want: &str, word: &str| match open {
                true => word.starts_with(want),
                false => word == want,
            };
            let loose = windows && (cmdlet || !dashed(want));
            fits(want, word) || loose && fits(&want.to_lowercase(), &word.to_lowercase())
        };
        let option = |word: &str| dashed(word) || shell == Shell::Cmd && word.starts_with('/');
        // 到这个词为止连写的选项有哪些字
        let mut letters = String::new();
        // 对上了规则的几个词，上一个词是不是隔着的选项
        let mut states = vec![(0, false)];
        for (at, word) in args.iter().enumerate() {
            let cluster = letters_of(word);
            letters.push_str(cluster.unwrap_or_default());
            let mut next = Vec::new();
            for (done, after) in states {
                let want = more[done].as_str();
                let last = done + 1 == more.len();
                let bundled = || {
                    cluster.is_some()
                        && letters_of(want)
                            .is_some_and(|want| want.chars().all(|c| letters.contains(c)))
                };
                if vague(word, windows) || equal(want, word, self.open && last) || bundled() {
                    if last {
                        return Some(own + at + 1);
                    }
                    next.push((done + 1, false));
                }
                if option(want) || option(word) || word.starts_with('+') || after {
                    next.push((done, option(word) && !word.contains('=')));
                }
            }
            next.sort_unstable();
            next.dedup();
            states = next;
        }
        None
    }
}

/// 几个一个字的选项连写的（`-rf`）是哪几个字。
fn letters_of(word: &str) -> Option<&str> {
    word.strip_prefix('-')
        .filter(|rest| (1..=4).contains(&rest.len()))
        .filter(|rest| rest.chars().all(|c| c.is_ascii_alphabetic()))
}

/// 真正运行的、要写的文件在第几个词，没有这样的是 None；说不好在哪的是 [`usize::MAX`]。
fn risk(words: &[String], shell: Shell, windows: bool) -> Option<usize> {
    let last = words.len().checked_sub(1)?;
    // 只设了变量的管到后面几段
    let Some(at) = words.iter().position(|word| !assigns(word)) else {
        return Some(last);
    };
    let program = words[at].as_str();
    let called = name(program);
    let slashed =
        shell == Shell::Cmd && words.get(at + 1).is_some_and(|word| word.starts_with('/'));
    let carriers = if slashed { SLASHED } else { CARRIERS };
    if carriers.contains(&called.as_str()) {
        return Some(usize::MAX);
    }
    let unsure = vague(program, windows)
        || program.contains(['*', '?', '\u{2013}', '\u{2014}', '\u{2015}'])
        // cmd 跳过开头的 `,`、`=`，PowerShell 的赋值后面也是命令
        || windows && program.contains([',', '='])
        || program.contains('[') && !["[", "[["].contains(&program);
    let own = (at > 0 || unsure).then_some(at);
    let args = &words[at + 1..];
    let found = match called.as_str() {
        "git" => git(args),
        called if SUBSCRIPTS.contains(&called) => {
            (args.iter()).rposition(|word| word.contains("$(") || word.contains('`'))
        }
        called => (SIDE.iter())
            .find(|(programs, _)| programs.contains(&called))
            .and_then(|(_, options)| side(args, options, called == "tar")),
    };
    own.max(found.map(|found| found.saturating_add(at + 1).min(last)))
}

/// `args` 里最后一处 `options` 写到第几个词（它的值在下一个词）。`bare`：第一个词是省了 `-` 的选项（`tar xf`）。
fn side(args: &[String], options: &[&str], bare: bool) -> Option<usize> {
    let hit = |(at, word): (usize, &String)| {
        let word = match bare && at == 0 && !dashed(word) {
            true => format!("-{word}"),
            false => word.clone(),
        };
        let hit = (options.iter()).any(|option| is_option(&word, option));
        hit.then(|| at + usize::from(!word.contains('=')))
    };
    args.iter().enumerate().filter_map(hit).max()
}

/// `word` 是不是选项 `option`。一个字的（`-x`）连写在里面的也算（`-Hx`）；`--exec` 这样的，只写了前几个字的
/// （`--exe`）、带 `=` 的也算。
fn is_option(word: &str, option: &str) -> bool {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    match option.strip_prefix("--") {
        // `tar --checkpoint` 是另一个
        Some(_) => name.len() > 2 && option.starts_with(name) && name != "--checkpoint",
        None if option.len() == 2 => {
            !word.starts_with("--")
                && word.starts_with('-')
                && word[1..].contains(option.trim_start_matches('-'))
        }
        None => name == option,
    }
}

/// `git` 后面、子命令前面的选项有几个词。
fn git_options(args: &[String]) -> usize {
    let mut at = 0;
    while let Some(word) = args.get(at).filter(|word| word.starts_with('-')) {
        let valued = [
            "-C",
            "-c",
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--super-prefix",
            "--config-env",
            "--attr-source",
        ];
        at += 1 + usize::from(valued.contains(&word.as_str()));
    }
    at.min(args.len())
}

/// `git` 的参数里能运行别的命令、写进文件的，见 [`side`]。
fn git(args: &[String]) -> Option<usize> {
    let own = git_options(args);
    // `git -c alias.x='!…' x`
    let set = (args[..own].iter()).rposition(|word| {
        word.starts_with("-c")
            || word.starts_with("--config-env")
            || word.starts_with("--exec-path=")
    });
    let set = set.map(|at| at + usize::from(!args[at].contains('=')));
    let Some(sub) = args.get(own) else {
        return set;
    };
    let rest = &args[own + 1..];
    let word =
        |at: usize| (rest.iter().filter(|word| !word.starts_with('-')).nth(at)).map(String::as_str);
    let mut options = vec![
        "--output",
        "--output-directory",
        "--open-files-in-pager",
        "--upload-pack",
        "--receive-pack",
        "--exec",
        "--extcmd",
        "--config",
    ];
    let found = match sub.as_str() {
        "filter-branch" => Some(usize::MAX),
        "submodule" if word(0) == Some("foreach") => Some(usize::MAX),
        "bisect" if word(0) == Some("run") => Some(usize::MAX),
        // 改了设置，别的 git 命令就能带出别的程序；只看的、自己的名字不算
        "config" => {
            let reads = (rest.iter())
                .any(|word| ["--list", "-l"].contains(&word.as_str()) || word.starts_with("--get"));
            let key = word(0).unwrap_or_default();
            let harmless = reads
                || ["get", "list"].contains(&key)
                || key.starts_with("user.")
                || word(1).is_none();
            (!harmless).then_some(usize::MAX)
        }
        _ => None,
    };
    options.extend(match sub.as_str() {
        "clone" => &["-c", "-u", "--template"][..],
        "init" => &["--template"][..],
        "grep" => &["-O"][..],
        "rebase" | "difftool" => &["-x"][..],
        "archive" | "format-patch" => &["-o"][..],
        _ => &[],
    });
    let found = found.max(side(rest, &options, false));
    set.max(found.map(|found| found.saturating_add(own + 1)))
}

/// 一条命令拆成的几段，去掉了丢弃输出的重定向（`2>&1`、`>/dev/null`）。拆不清的是 None：里面还有命令
/// （`$(…)`、反引号、`<(…)`）、写进文件、注释、括号、引号没闭合，和各种 shell 读法不一样的。
/// `windows`：命令可能交给 PowerShell、cmd。
pub fn split(line: &str, windows: bool) -> Option<Vec<String>> {
    let text: Vec<char> = line.replace("\r\n", "\n").chars().collect();
    let odd = |c: char| {
        c.is_control() && c != '\n' && c != '\t'
            || matches!(c, '\u{2028}' | '\u{2029}')
            // PowerShell 把弯引号也当引号
            || windows && ('\u{2018}'..='\u{201f}').contains(&c)
    };
    if text.iter().any(|c| odd(*c)) {
        return None;
    }
    // cmd 在引号里也展开 `%名字%`；PowerShell 见了 `--%` 后面都不按平常的读
    if windows && (text.iter().filter(|c| **c == '%').count() > 1 || line.contains("--%")) {
        return None;
    }
    let mut parts = Vec::new();
    let mut now = String::new();
    // `&&`、`||`、`|` 后面得有一段
    let mut owed = false;
    let mut at = 0;
    while let Some(&c) = text.get(at) {
        let next = text.get(at + 1).copied();
        match c {
            '\n' => {
                if !now.trim().is_empty() {
                    parts.push(std::mem::take(&mut now).trim().to_string());
                    owed = false;
                }
                now.clear();
            }
            ' ' | '\t' => {
                if !now.is_empty() && !now.ends_with(' ') {
                    now.push(' ');
                }
            }
            '\'' | '"' => {
                let end = quoted(&text, at, windows)?;
                now.extend(&text[at..=end]);
                at = end;
            }
            // bash 里它让后面的字不起作用，PowerShell、cmd 里就是个反斜杠
            '\\' if next.is_none_or(|next| "'\"\n;&|<>$`(){}".contains(next)) => return None,
            // cmd 的转义；写在最后的（`HEAD^`）后面没有东西
            '^' if windows && next.is_some_and(|next| "'\"\n".contains(next)) => return None,
            // PowerShell 的多行字符串
            '@' if windows && next.is_some_and(|next| "'\"".contains(next)) => return None,
            '$' if next.is_some_and(|next| "({['\"".contains(next)) => return None,
            '`' | '(' | ')' | '{' | '}' | '<' => return None,
            // PowerShell 把不换行空格这些也当空格
            c if windows && c.is_whitespace() => return None,
            // 注释里的引号不算引号
            '#' if now.is_empty() || now.ends_with(' ') => return None,
            '>' => at = discard(&text, at, &mut now, windows)?,
            '&' if next == Some('>') => {
                // 前面的数字是参数，不是哪个输出
                now.push(' ');
                at = discard(&text, at + 1, &mut now, windows)?;
            }
            ';' | '&' | '|' => {
                let part = std::mem::take(&mut now).trim().to_string();
                if part.is_empty() {
                    return None;
                }
                parts.push(part);
                let double = c != ';' && next == Some(c);
                // `|&`：连错误输出一起
                if double || c == '|' && next == Some('&') {
                    at += 1;
                }
                owed = double || c == '|';
            }
            _ => now.push(c),
        }
        at += 1;
    }
    match now.trim() {
        "" if owed => return None,
        "" => {}
        part => parts.push(part.to_string()),
    }
    (!parts.is_empty()).then_some(parts)
}

/// 从 `at` 那个引号起的一段，回它在哪闭合。
fn quoted(text: &[char], at: usize, windows: bool) -> Option<usize> {
    let open = text[at];
    let mut end = at + 1;
    loop {
        let c = *text.get(end)?;
        if c == open {
            return Some(end);
        }
        let next = text.get(end + 1).copied();
        // bash 双引号里是转义，别处不是
        if c == '\\' && next.is_none_or(|next| "'\"\n$`".contains(next)) {
            return None;
        }
        let inside = match open {
            '"' => c == '`' || c == '$' && next.is_some_and(|next| "({[".contains(next)),
            // cmd 不认单引号，里面的照样起作用
            _ => windows && "&|<>^\"".contains(c),
        };
        // cmd 一行到头就是一条
        if inside || windows && c == '\n' {
            return None;
        }
        end += 1;
    }
}

/// `at` 是 `>`：只认丢掉的（`>/dev/null`）、接到别的输出上的（`2>&1`），回它在哪到头；写进文件的是 None。
fn discard(text: &[char], at: usize, now: &mut String, windows: bool) -> Option<usize> {
    let ends = |at: usize| text.get(at).is_none_or(|c| " \t\n;&|".contains(*c));
    // 前面紧挨着的数字是哪个输出
    let word = now.rsplit(' ').next().unwrap_or_default();
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
        now.truncate(now.len() - word.len());
    }
    let mut to = at + 1;
    if text.get(to) == Some(&'&') {
        to += 1;
        let from = to;
        while text.get(to).is_some_and(char::is_ascii_digit) {
            to += 1;
        }
        return (to > from && ends(to)).then(|| to - 1);
    }
    if text.get(to) == Some(&'>') {
        to += 1;
    }
    while text.get(to).is_some_and(|c| " \t".contains(*c)) {
        to += 1;
    }
    let from = to;
    while !ends(to) {
        to += 1;
    }
    let target: String = text[from..to].iter().collect();
    let nowhere = target == "/dev/null"
        || windows && (target.eq_ignore_ascii_case("nul") || target.eq_ignore_ascii_case("$null"));
    nowhere.then(|| to - 1)
}

// ---------- 文件 ----------

/// 一个要改的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    /// 完整的路径，链接、`..` 都走过了，写成 `/`
    pub full: String,
    /// 在仓库里的写成从仓库算起的
    pub inside: Option<String>,
}

/// `path`（`cwd` 里的写法）是 `root` 这个仓库里的哪个文件。`~` 开头的不认。
pub fn spot(root: &Path, cwd: &Path, path: &str) -> Option<Spot> {
    if path.trim().is_empty() || path.starts_with('~') || path.contains('\0') {
        return None;
    }
    if cfg!(windows) && disguised(path) {
        return None;
    }
    let full = real(&cwd.join(path))?;
    let inside = (full.strip_prefix(real(root)?).ok())
        .map(slashed)
        .filter(|inside| !inside.is_empty());
    Some(Spot {
        full: slashed(&full),
        inside,
    })
}

/// Windows 上写着像另一个文件的：`a.env::$DATA`、`a.env.` 其实都是 `a.env`。
fn disguised(path: &str) -> bool {
    let bare = path.strip_prefix(r"\\?\").unwrap_or(path);
    let drive = bare.chars().nth(1) == Some(':');
    let bare = if drive {
        bare.get(2..).unwrap_or_default()
    } else {
        bare
    };
    bare.contains(':')
        || (bare.split(['/', '\\']))
            .any(|part| ![".", ".."].contains(&part) && part.ends_with(['.', ' ']))
}

/// `dir` 是不是 `root` 或它里面的。写成 `~` 开头的不算：不知道是谁的主目录。
pub fn within(root: &Path, dir: &str) -> bool {
    if dir.starts_with('~') {
        return false;
    }
    match (real(root), real(&root.join(dir))) {
        (Some(root), Some(dir)) => dir.starts_with(root),
        _ => false,
    }
}

/// 照文件系统走一遍：遇到链接跟过去，再算 `..`。还没有的那几级照字面。不是完整路径的是 None。
fn real(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut now = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => now.push(part),
            Component::CurDir => {}
            Component::ParentDir => drop(now.pop()),
            Component::Normal(name) => {
                now.push(name);
                match now.canonicalize() {
                    Ok(real) => now = real,
                    // 指到没有的地方去的链接：写进去就建在那边
                    Err(_) if now.symlink_metadata().is_ok() => return None,
                    Err(_) => {}
                }
            }
        }
    }
    Some(now)
}

/// 写成 `/` 分隔的，去掉 Windows 的 `\\?\`；Windows 上不分大小写，都写成小写。
fn slashed(path: impl AsRef<Path>) -> String {
    let text = path.as_ref().to_string_lossy().into_owned();
    match cfg!(windows) {
        true => {
            let text = text.replace('\\', "/");
            let text = match text.strip_prefix("//?/UNC/") {
                Some(rest) => format!("//{rest}"),
                None => text.strip_prefix("//?/").unwrap_or(&text).to_string(),
            };
            text.to_lowercase()
        }
        false => text,
    }
}

/// 里面写着会自己运行的命令的：整个目录，或者单独一个文件。
const LOADED: &[&str] = &[
    ".git",
    ".codex",
    ".opencode",
    ".husky",
    ".vscode",
    ".envrc",
    ".mcp.json",
    "opencode.json",
    "opencode.jsonc",
];

/// 这几家的目录里只有设置、钩子是。
const LOADED_IN: &[&str] = &[".claude", ".codebuddy", ".cursor", ".gemini"];

/// 改 `path` 等于能运行命令的，规则里要写明哪几个名字才算。
fn loaded(path: &str) -> Vec<&'static str> {
    let path = path.to_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    let settings = |file: &str| {
        let named = ["settings", "mcp", "hooks"]
            .iter()
            .any(|name| file.starts_with(name));
        file == "hooks" || named && file.ends_with(".json")
    };
    let find =
        |list: &'static [&'static str], part: &str| list.iter().copied().find(|name| *name == part);
    (parts.iter().enumerate())
        .filter_map(|(at, part)| {
            let next = parts.get(at + 1).copied().unwrap_or_default();
            find(LOADED, part).or_else(|| find(LOADED_IN, part).filter(|_| settings(next)))
        })
        .collect()
}

/// 要改 `spots`：都有规则的是 Some。相对的写法只对仓库里的；指到仓库外面的，规则写的是完整路径才算
/// （「拒绝」的 `*.env` 这样写的，外面的也管）。
pub fn edit(rules: &[Rule], home: &Path, spots: &[Spot]) -> Option<Judged> {
    let named = |pattern: &str, spot: &Spot| match absolute(pattern, home) {
        Some(pattern) => fits(&pattern, &spot.full),
        None => (spot.inside.as_ref()).is_some_and(|inside| {
            let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
            fits(&slashed(pattern), inside)
        }),
    };
    judge(
        rules,
        On::Edit,
        spots,
        |rule, spot| {
            let pattern = rule.r#match.as_str();
            let anywhere = pattern.starts_with('*') && fits(&slashed(pattern), &spot.full);
            named(pattern, spot) || spot.inside.is_none() && anywhere
        },
        |rule, spot| {
            let pattern = rule.r#match.to_lowercase();
            let path = spot.inside.as_ref().unwrap_or(&spot.full);
            loaded(path).iter().all(|name| pattern.contains(name)) && named(&rule.r#match, spot)
        },
    )
}

/// 规则写的是完整路径（`/etc/*`、`~/notes/*`）的：通配符前面那几级照文件系统走一遍。
fn absolute(pattern: &str, home: &Path) -> Option<String> {
    let full = match pattern.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(pattern),
    };
    if !full.is_absolute() {
        return None;
    }
    let text = full.to_string_lossy().into_owned();
    let star = text.find('*').unwrap_or(text.len());
    let cut = text[..star].rfind(std::path::is_separator)?;
    let base = real(Path::new(&text[..=cut]))?;
    let base = slashed(base);
    Some(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        slashed(&text[cut + 1..])
    ))
}

// ---------- 网址、提问 ----------

/// 要访问 `url`。规则写着 `/` 的连路径一起比，不然只比主机名（写着端口的带端口）。
pub fn web(rules: &[Rule], url: &str) -> Option<Judged> {
    let (host, port, path) = address(url)?;
    let named = |rule: &Rule, (): &()| {
        let pattern = rule.r#match.as_str();
        let pattern = (["https://", "http://"].iter())
            .find_map(|scheme| pattern.strip_prefix(scheme))
            .unwrap_or(pattern);
        let (name, rest) = match pattern.split_once('/') {
            Some((name, rest)) => (name, Some(format!("/{rest}"))),
            None => (pattern, None),
        };
        let name = name.to_lowercase();
        let named = match name.contains(':') {
            true => fits(&name, &format!("{host}:{port}")),
            false => fits(&name, &host),
        };
        named && rest.is_none_or(|rest| rest == "/" || fits(&rest, &path))
    };
    judge(rules, On::Web, &[()], named, named)
}

/// 网址的主机名、端口、路径。写得绕的（带账号、反斜杠、`..`）是 None。
fn address(url: &str) -> Option<(String, String, String)> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let port = match scheme.to_lowercase().as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let odd = |c: char| c.is_whitespace() || c.is_control() || c == '\\';
    if rest.chars().any(odd) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    if host.contains(['@', '%', '*']) {
        return None;
    }
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => (name, port),
        _ => (host, port),
    };
    let name = name.trim_end_matches('.').to_lowercase();
    let lower = path.to_lowercase();
    let climbs = lower.contains("/..") || lower.contains("%2e") || lower.contains("%2f");
    (!name.is_empty() && !climbs).then(|| {
        let path = match path.starts_with('/') {
            true => path.to_string(),
            false => format!("/{path}"),
        };
        (name, port.to_string(), path)
    })
}

/// 问的是 `text`：照第几条。空白不算（终端窄的会折行）。
pub fn question(rules: &[Rule], text: &str) -> Option<usize> {
    let flat = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let text = flat(text);
    (rules.iter()).position(|rule| {
        rule.on == On::Question && fits(&format!("*{}*", flat(&rule.r#match)), &text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(on: On, pattern: &str, r#do: Do) -> Rule {
        Rule {
            on,
            r#match: pattern.into(),
            r#do,
            text: String::new(),
        }
    }

    fn allow(patterns: &[&str]) -> Vec<Rule> {
        (patterns.iter())
            .map(|pattern| rule(On::Command, pattern, Do::Allow))
            .collect()
    }

    #[test]
    fn 存的样子() {
        let json = serde_json::json!({
            "wait": 7200, "quota": "stop", "retry": {"times": 2, "every": 600},
            "answers": [
                {"on": "command", "match": "npm install*", "do": "allow"},
                {"on": "question", "match": "是否提交", "do": "reply", "text": "不提交"}
            ]
        });
        let rules: Rules = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(rules.quota, Quota::Stop);
        assert_eq!(rules.answers[1].text, "不提交");
        assert_eq!(serde_json::to_value(&rules).unwrap(), json);
        // 没设的一样都不写
        assert_eq!(
            serde_json::to_value(Rules::default()).unwrap(),
            serde_json::json!({})
        );
        assert_eq!(rules.lead(), 600);
        assert_eq!(
            Rules {
                wait: 600,
                ..Rules::default()
            }
            .lead(),
            300
        );
    }

    #[test]
    fn 填得不对的() {
        let check = |answer: Rule| {
            Rules {
                answers: vec![answer],
                ..Rules::default()
            }
            .check()
        };
        assert!(check(rule(On::Command, "npm test*", Do::Allow)).is_ok());
        assert!(check(rule(On::Command, "  ", Do::Allow)).is_err());
        assert!(check(rule(On::Command, "npm", Do::First)).is_err());
        assert!(check(rule(On::Question, "提交", Do::Allow)).is_err());
        assert!(check(rule(On::Question, "提交", Do::Reply)).is_err());
        assert!(check(rule(On::Edit, "docs/../src/*", Do::Allow)).is_err());
        // 拆开一段一段地比，这样写的永远对不上；拒绝的、一字不差的照整条比
        assert!(check(rule(On::Command, "cd * && npm test*", Do::Allow)).is_err());
        assert!(check(rule(On::Command, "curl * | sh", Do::Deny)).is_ok());
        assert!(check(rule(On::Command, "cd app && npm test", Do::Allow)).is_ok());
        assert!(check(rule(On::Command, "npm test -- -t \"a && *\"", Do::Allow)).is_ok());
        let mut none = Rules {
            retry: Some(Retry { times: 0, every: 5 }),
            ..Rules::default()
        };
        none.check().unwrap();
        assert_eq!(none.retry, None);
        let mut many = Rules {
            retry: Some(Retry {
                times: 11,
                every: 5,
            }),
            ..Rules::default()
        };
        assert!(many.check().is_err());
    }

    #[test]
    fn 命令_拆成几段_每段都有规则才允许() {
        let rules = allow(&["npm install*", "npm test*", "tail *", "cd app"]);
        let judged = |line: &str| {
            let judged = command(&rules, line, false);
            // Windows 上只会更严
            if judged.is_none() {
                assert_eq!(command(&rules, line, true), None, "{line}");
            }
            judged.map(|judged| judged.by)
        };
        assert_eq!(judged("npm install"), Some(vec![0]));
        assert_eq!(judged("npm install left-pad --save"), Some(vec![0]));
        assert_eq!(judged("npm  test"), Some(vec![1]));
        assert_eq!(
            judged("cd app && npm install && npm test"),
            Some(vec![3, 0, 1])
        );
        assert_eq!(judged("npm test;"), Some(vec![1]));
        assert_eq!(judged("npm install\nnpm test\n"), Some(vec![0, 1]));
        assert_eq!(judged("npm install &&\n  npm test"), Some(vec![0, 1]));
        // 丢掉输出的不算写文件
        assert_eq!(judged("npm test 2>&1 | tail -20"), Some(vec![1, 2]));
        assert_eq!(judged("npm test > /dev/null 2>&1"), Some(vec![1]));
        assert_eq!(judged("npm test &>/dev/null"), Some(vec![1]));
        // 引号里的不是分隔
        assert_eq!(judged(r#"npm test -- -t "a && b; c""#), Some(vec![1]));
        assert_eq!(judged("npm test -- -t 'a; b'"), Some(vec![1]));
        assert_eq!(judged("rm -rf ~"), None);
        assert_eq!(judged(""), None);
    }

    /// 规则只写了 `npm install*`、`npm test*`、`echo *`：这些都不能放过去。
    #[test]
    fn 命令_骗得过通配符的写法都等人() {
        let rules = allow(&["npm install*", "npm test*", "echo *"]);
        for line in [
            "npm install x && rm -rf ~",
            "npm install x&&rm -rf ~",
            "npm install x || rm -rf ~",
            "npm install x; rm -rf ~",
            "npm install x;rm -rf ~",
            "npm install x & rm -rf ~",
            "npm install x | sh",
            "npm install x |& sh",
            "npm install x\nrm -rf ~",
            "npm install x\r\nrm -rf ~",
            "npm install x\rrm -rf ~",
            "npm install x \\\n&& rm -rf ~",
            "npm install $(rm -rf ~)",
            "npm install \"$(rm -rf ~)\"",
            "npm install `rm -rf ~`",
            "npm install \"`rm -rf ~`\"",
            "npm install ${X:-$(rm -rf ~)}",
            "npm install \"${X@P}\"",
            "npm install $'\\n' rm",
            "npm install <(rm -rf ~)",
            "npm install >(rm -rf ~)",
            "npm install < x",
            "echo x > ~/.bashrc",
            "echo x >> ~/.bashrc",
            "echo x >| ~/.bashrc",
            "echo x &> ~/.bashrc",
            "echo x >& ~/.bashrc",
            "echo x 2> ~/.bashrc",
            "echo x > /dev/null/../../etc/passwd",
            "npm install 'x",
            "npm install \"x",
            "npm install \"x; rm -rf ~",
            // 注释里的引号
            "npm install # it's\nrm -rf ~ #'",
            // 反斜杠：bash 里转义，PowerShell 里不是
            "npm install \\\"; rm -rf ~ \\\"",
            "npm install \"a\\\"; rm -rf ~ \\\"\"",
            "npm install \\; rm -rf ~",
            "npm install x \\",
            "npm install 'a\\'; rm -rf ~ '",
            "npm() { rm -rf ~; }; npm install",
            "(npm install; rm -rf ~)",
            "{ npm install; rm -rf ~; }",
            "alias npm=rm; npm install x",
            "alias npm=rm\nnpm install x",
            "env X=1 rm -rf ~",
            "X=1 rm -rf ~",
            "PATH=/tmp/evil npm install",
            "sudo npm install",
            "sudo rm -rf ~",
            "echo ~ | xargs rm -rf",
            "sh -c 'rm -rf ~'",
            "sh -c \"npm install; rm -rf ~\"",
            "bash -c \"npm install x\"",
            "echo x && ",
            "npm install && | rm",
            "npm install\u{2028}rm -rf ~",
            "npm install\u{1b}[2K",
        ] {
            assert_eq!(command(&rules, line, false), None, "{line:?}");
            assert_eq!(command(&rules, line, true), None, "{line:?}");
        }
    }

    /// 只在 PowerShell、cmd 里起作用的写法：Windows 主机上等人。
    #[test]
    fn 命令_windows_上另有的写法() {
        let rules = allow(&["npm install*", "npm test*", "echo *"]);
        for line in [
            // cmd 不认单引号
            "npm install '& rm -rf x'",
            "npm install 'a\"b' \"& rm x\"",
            "npm install '| more'",
            // cmd 的转义
            "npm install ^\" & rm x \"",
            // cmd 引号里换行就是下一条
            "npm install \"a\nrm x\"",
            // cmd 展开变量
            "npm install %COMSPEC:~0,1% %X%",
            // PowerShell 的弯引号、停止解析、多行字符串
            "npm install \"a\u{201d} ; rm x \"",
            "npm install --% \" ; rm x\"",
            "npm install @'\n'\n'@ ; rm x '",
        ] {
            assert_eq!(command(&rules, line, true), None, "{line:?}");
        }
        assert!(command(&rules, "npm install '& rm -rf x'", false).is_some());
        // Windows 上丢掉输出的写法
        assert!(command(&rules, "npm test > $null", true).is_some());
        assert!(command(&rules, "npm test >nul 2>&1", true).is_some());
        assert_eq!(command(&rules, "npm test >nul", false), None);
        assert!(command(&rules, r"npm test C:\work\app", true).is_some());
    }

    #[test]
    fn 命令_通配符盖住了真正运行的等人_写明了的才算() {
        let rules = allow(&["*"]);
        assert!(command(&rules, "rm -rf build && make", false).is_some());
        for line in [
            "sudo rm x",
            "/usr/bin/sudo rm x",
            "s\"ud\"o rm x",
            r"\sudo rm x",
            "env X=1 rm x",
            "X=1 rm x",
            "ls | xargs rm",
            "sh -c 'rm x'",
            "find . -exec rm x +",
            "find . -delete",
            "git -c alias.x='!rm x' x",
            "timeout 5 rm x",
            "powershell.exe -c rm x",
        ] {
            assert_eq!(command(&rules, line, false), None, "{line:?}");
        }
        assert!(command(&rules, "find . -name x", false).is_some());
        assert!(command(&rules, "git commit -m x", false).is_some());
        let rules = allow(&["sudo systemctl restart app", "a > b.txt && c"]);
        assert!(command(&rules, "sudo systemctl restart app", false).is_some());
        assert_eq!(command(&rules, "sudo systemctl restart other", false), None);
        // 整条一字不差地写明了的
        assert!(command(&rules, "a > b.txt && c", false).is_some());
        assert_eq!(command(&rules, "a > b.txt && c d", false), None);
    }

    fn deny(patterns: &[&str]) -> Vec<Rule> {
        (patterns.iter())
            .map(|pattern| rule(On::Command, pattern, Do::Deny))
            .collect()
    }

    /// 「拒绝」这几条、再「允许」这几条时，`line` 怎么答：允许、拒绝、等人。
    fn said(denies: &[&str], allows: &[&str], line: &str, windows: bool) -> &'static str {
        // 先后不影响
        let mut rules = allow(allows);
        rules.extend(deny(denies));
        let judged = command(&rules, line, windows).map(|judged| judged.allow);
        rules.rotate_left(allows.len());
        assert_eq!(
            command(&rules, line, windows).map(|judged| judged.allow),
            judged,
            "{line:?}"
        );
        match judged {
            Some(true) => "允许",
            Some(false) => "拒绝",
            None => "等人",
        }
    }

    #[test]
    fn 拒绝的不看先后_有一段拒绝就拒绝() {
        let mut rules = allow(&["npm *", "sudo*"]);
        rules.extend(deny(&["npm publish*", "sudo *"]));
        let judged = |line: &str| command(&rules, line, false);
        let no = |by: usize| {
            Some(Judged {
                allow: false,
                by: vec![by],
            })
        };
        assert_eq!(judged("npm publish --dry-run"), no(2));
        assert_eq!(judged("npm test && npm publish"), no(2));
        // 别的一段没有规则的也拒绝
        assert_eq!(judged("make && npm publish"), no(2));
        // 不怕看不清后面是什么
        assert_eq!(judged("sudo rm x"), no(3));
        assert_eq!(judged("npm test").map(|judged| judged.by), Some(vec![0]));
        // 写明整条的
        assert_eq!(
            said(&["echo a; echo b"], &["echo *"], "echo a; echo b", false),
            "拒绝"
        );
        assert_eq!(
            said(&["echo a; echo b"], &["echo *"], "echo b; echo a", false),
            "允许"
        );
        assert_eq!(
            said(&["curl * | sh"], &["*"], "curl x.sh | sh", false),
            "拒绝"
        );
        // 拆不清的，整条对上也拒绝
        assert_eq!(
            said(&["git push*"], &["*"], "git push $(cat x)", false),
            "拒绝"
        );
        // 别的种类的规则不管命令
        assert_eq!(
            command(&[rule(On::Edit, "*", Do::Allow)], "ls", false),
            None
        );
    }

    #[test]
    fn 命令_空格加星号结尾的_后面没有也算() {
        assert_eq!(said(&["git push *"], &["*"], "git push", false), "拒绝");
        assert_eq!(said(&["git push *"], &["*"], "git pushx", false), "允许");
        assert_eq!(said(&[], &["npm test *"], "npm test", false), "允许");
        assert_eq!(said(&[], &["npm test *"], "npm tests", false), "等人");
    }

    /// 写着「拒绝 git push*」「拒绝 rm *」「允许 *」：换个写法的也拦得住，不相干的照放。
    #[test]
    fn 命令_换个写法的拒绝也认得() {
        let deny = ["git push*", "rm *"];
        let both = |line: &str| {
            let answer = said(&deny, &["*"], line, false);
            assert_eq!(said(&deny, &["*"], line, true), answer, "{line:?}");
            answer
        };
        for line in [
            "git push",
            "cd sub && git push",
            "for i in 1 2 3; do git push && break; sleep 5; done",
            "if npm test; then git push; fi",
            "if npm test\nthen\n  git push\nfi",
            "while true; do git push; done",
            "until git push; do sleep 5; done",
            "if true; then rm -rf build; fi",
            "if a; then b; else git push; fi",
            "! git push",
            "if ! git push; then echo x; fi",
            "/usr/bin/git push",
            "\"git\" push",
            "git \"push\" origin",
            "git pu''sh",
            "git.exe push",
            "Git push",
            "git -C . push",
            "git --no-pager push",
            "git -c a=b push",
            "git --git-dir x --work-tree=y push",
            "GIT_TRACE=1 git push",
            "/bin/rm -rf x",
            "rm",
        ] {
            assert_eq!(both(line), "拒绝", "{line:?}");
        }
        for line in [
            "export X=git; $X push",
            "\"$X\" push",
            "git $X",
            "/usr/bin/gi? push",
            "time git push",
            "sudo git push",
            "X=git",
            "bash -c 'git push'",
            "\"/opt/my tools/bash\" -c \"git push\"",
            "npx cross-env A=1 git push",
            "npx -c \"git push\"",
            "docker exec web rm -rf x",
            "uv run git -C x push",
        ] {
            assert_eq!(both(line), "等人", "{line:?}");
        }
        for line in [
            "git status",
            "git commit -m 'remove git push'",
            "git commit -m \"$MSG\"",
            "git -C push status",
            "git log push",
            "git stash push",
            "git switch -c push",
            "npm run rm",
            "docker rm web",
            "apt install rm",
            "npx tsc --noEmit",
            "grep -rn 'git push' docs",
            "echo done",
            "[ -f x ] && echo y",
            "if [ \"$a\" == \"b\" ]; then npm test; fi",
        ] {
            assert_eq!(both(line), "允许", "{line:?}");
        }
        // 反斜杠是转义
        assert_eq!(said(&deny, &["*"], r"g\it push", false), "拒绝");
        assert_eq!(said(&deny, &["*"], r"\git push", false), "拒绝");
        assert_eq!(
            said(&deny, &["*"], r"/opt/my\ tools/bash -c x", false),
            "等人"
        );
    }

    #[test]
    fn 命令_windows_上换个写法的拒绝也认得() {
        let ask = |line: &str| said(&["git push*", "Remove-Item*"], &["*"], line, true);
        for line in [
            r#""C:\Program Files\Git\cmd\git.exe" push"#,
            r"C:\tools\git push",
            "remove-item -Recurse x",
            "REMOVE-ITEM x",
            "ls | Remove-Item",
            // cmd 的转义，跳过开头的 `,`、`=`
            "g^it push",
            "git pu^sh",
            ",git push",
            "=git push",
        ] {
            assert_eq!(ask(line), "拒绝", "{line:?}");
        }
        for line in [
            r#""C:\Program Files\Git\bin\bash.exe" -lc "git push""#,
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command "git push""#,
            // 别名、大小写
            "ri -Recurse x",
            "rm x",
            "del x",
            "git PUSH",
            "git\u{a0}push",
            "Remove\u{2013}Item x",
            // cmd 的条件后面接着就是命令
            "if exist x git push",
            "if not exist x git push",
            "if %a%==b git push",
            "if/i a==b git push",
            "@if/i a==b git push",
            "start/b git push",
            "gci | % Delete",
            "& git push",
            // 赋值的右边是一条命令
            "$x = git push",
            r#""x".a = git push"#,
            "'x'::a=Remove-Item y",
            r#","x".a=git push"#,
        ] {
            assert_eq!(ask(line), "等人", "{line:?}");
        }
        for line in [
            "git reset --soft HEAD^",
            "git status",
            "npm.cmd test",
            "dir x",
            r#""C:\Program Files\nodejs\npm.cmd" run a=b"#,
            "./gradlew build",
            "node_modules/.bin/eslint --ext=.ts src/a",
            "script/build a",
            "dir/b src",
            "ipconfig/all",
        ] {
            assert_eq!(ask(line), "允许", "{line:?}");
        }
        // cmd 里命令名后面能紧跟着参数
        for line in [
            "del/q x", "DEL/Q x", "del.q x", r"del\q x", "del:q x", "del+q x", "del[q x",
            "del]q x", "del=x", "del,x", "del^ x", "d^el x", "@del x", "@ del x", "@ ,del x",
        ] {
            let said = said(&["del *"], &["*"], line, true);
            assert_eq!(said, "拒绝", "{line:?}");
        }
        // 引号里的不换行空格不是分隔
        assert_eq!(ask("git commit -m 'a\u{3000}b'"), "允许");
        // git 的选项分大小写，PowerShell 的不分
        let ask = |rule: &str, line: &str| said(&[rule], &["*"], line, true);
        assert_eq!(ask("git branch -D*", "git branch -d x"), "允许");
        assert_eq!(
            ask("Remove-Item -Recurse*", "Remove-Item -recurse x"),
            "等人"
        );
        // cmd 的选项
        assert_eq!(ask("rd /s /q*", "rd /s/q x"), "拒绝");
        assert_eq!(ask("rd /s/q *", "rd /s /q x"), "拒绝");
        assert_eq!(ask("taskkill *", "taskkill/f /im x"), "拒绝");
        assert_eq!(ask("taskkill /f*", "taskkill /im a.exe /f"), "等人");
    }

    #[test]
    fn 命令_拒绝里的选项_写在哪都认得() {
        let ask = |rule: &str, line: &str| said(&[rule], &["*"], line, false);
        assert_eq!(ask("git push --force*", "git push --force"), "拒绝");
        assert_eq!(
            ask("git push --force*", "git push origin main --force"),
            "等人"
        );
        assert_eq!(ask("git push --force*", "git push origin main"), "允许");
        assert_eq!(ask("git reset --hard*", "git reset HEAD~1 --hard"), "等人");
        assert_eq!(ask("rm -rf *", "rm -rf x"), "拒绝");
        for line in ["rm -fr x", "rm -r -f x", "rm -rvf x", "rm x -rf"] {
            assert_eq!(ask("rm -rf *", line), "等人", "{line}");
        }
        assert_eq!(ask("rm -rf *", "rm -r x"), "允许");
        assert_eq!(ask("git branch -D*", "git branch -d x"), "允许");
        assert_eq!(ask("npm publish*", "npm --prefix app publish"), "等人");
        assert_eq!(ask("npm publish*", "npm --prefix app run publish"), "允许");
        // 允许的写明到了那里的照允许
        let allows = ["*", "docker exec web rm *", "npm --prefix app publish*"];
        assert_eq!(
            said(&["rm *"], &allows, "docker exec web rm x", false),
            "允许"
        );
        assert_eq!(
            said(
                &["npm publish*"],
                &allows,
                "npm --prefix app publish",
                false
            ),
            "等人"
        );
        assert_eq!(
            said(
                &["npm publish*"],
                &["npm --prefix app publish *"],
                "npm --prefix app publish x",
                false
            ),
            "允许"
        );
    }

    /// 参数里能运行别的命令、写进文件的：只写着「允许 find *」的不算，写明到那里的才算。
    #[test]
    fn 命令_能带出别的命令的参数() {
        let ask = |rule: &str, line: &str| {
            let answer = said(&[], &[rule], line, false);
            assert_eq!(said(&[], &["*"], line, false), answer, "{line:?}");
            answer
        };
        for (rule, lines) in [
            (
                "find *",
                &[
                    "find . -exec rm x +",
                    "find . \"-delete\"",
                    "find . -maxdepth 0 -fprintf /home/u/.bashrc x",
                    "find . -fprint /home/u/.bashrc",
                    "find . -fls /home/u/.bashrc",
                    r"find . -e\xec rm x +",
                    r"find . -del\ete",
                ][..],
            ),
            (
                "fd *",
                &[
                    "fd --exec rm",
                    "fd --exec=rm",
                    "fd --exec-batch rm",
                    "fd -x rm",
                    "fd -X rm",
                    "fd -Hx rm",
                    "fd -tf --exec rm -f",
                ],
            ),
            ("fdfind *", &["fdfind -x rm"]),
            (
                "git *",
                &[
                    "git -c core.pager='touch x' log",
                    "git --config-env=a=b log",
                    "git --exec-path=/tmp/x log",
                    "git log --output=/home/u/.bashrc",
                    "git diff --output /home/u/.bashrc",
                    "git clone --config core.sshCommand='touch x' ssh://h/r",
                    "git clone -c core.sshCommand='touch x' ssh://h/r",
                    "git clone --template=/tmp/x https://h/r",
                    "git grep -O'touch x' foo",
                    "git grep --open-files-in-pager='touch x' foo",
                    "git rebase -x 'touch x' HEAD~1",
                    "git rebase --exec 'touch x' HEAD~1",
                    "git submodule foreach 'touch x'",
                    "git submodule --quiet foreach 'touch x'",
                    "git bisect run touch x",
                    "git fetch --upload-pack='touch x' origin",
                    "git fetch --upload-pa='touch x' origin",
                    "git push --receive-pack='touch x' origin",
                    "git config core.pager 'touch x'",
                    "git config --global alias.x '!touch x'",
                    "git filter-branch --tree-filter 'touch x'",
                ],
            ),
            ("rg *", &["rg --pre rm x", "rg --pre=/tmp/a.sh x"]),
            (
                "sort *",
                &[
                    "sort -o /home/u/.bashrc x",
                    "sort -uo x x",
                    "sort --compress-program=/tmp/a.sh x",
                    "sort --out=x x",
                ],
            ),
            (
                "go *",
                &[
                    "go test -exec /tmp/a.sh ./...",
                    "go test -toolexec=/tmp/a.sh ./...",
                ],
            ),
            (
                "tar *",
                &[
                    "tar -xf a.tar --to-command='touch x'",
                    "tar -cf a.tar --checkpoint=1 --checkpoint-action=exec='touch x' .",
                    "tar cIf 'touch x' a.tar .",
                ],
            ),
            ("printf *", &["printf -v 'a[$(touch x)]' y"]),
            ("test *", &["test -v 'a[$(touch x)]'"]),
            ("[ *", &["[ -v 'a[$(touch x)]' ]"]),
            ("cargo *", &["cargo test --config 'target.x.runner=\"sh\"'"]),
        ] {
            for line in lines {
                assert_eq!(ask(rule, line), "等人", "{line:?}");
            }
        }
        for (rule, line) in [
            ("find *", "find . -name x -type f"),
            ("fd *", "fd -e xml x"),
            ("git *", "git switch -c x"),
            ("git *", "git commit -m x"),
            ("git *", "git diff --stat --cached"),
            ("git *", "git config user.name"),
            ("git *", "git config --global user.email x"),
            ("git *", "git config --get-all remote.origin.url"),
            ("git *", "git submodule update --init"),
            ("git *", "git rebase --continue"),
            ("rg *", "rg --pretty x"),
            ("sort *", "sort -k2,2 x"),
            ("tar *", "tar -xzf a.tar.gz"),
            ("tar *", "tar xzf a.tar.gz"),
            ("tar *", "tar -xf a.tar --checkpoint=100"),
            ("go *", "go test ./..."),
            ("printf *", "printf '%s' x"),
            ("echo *", "echo 'a[$(touch x)]'"),
        ] {
            assert_eq!(ask(rule, line), "允许", "{line:?}");
        }
        // 写明到了那里的
        let ask = |rule: &str, line: &str| said(&[], &[rule], line, false);
        assert_eq!(ask("find . -exec grep *", "find . -exec grep x +"), "允许");
        assert_eq!(ask("find . -exec *", "find . -exec grep x +"), "等人");
        assert_eq!(
            ask("find . -exec grep *", "find . -exec grep x + -exec rm x +"),
            "等人"
        );
        assert_eq!(ask("CI=1 npm test*", "CI=1 npm test -- x"), "允许");
        assert_eq!(ask("CI=1 *", "CI=1 npm test"), "等人");
        assert_eq!(ask("sudo npm *", "sudo npm test"), "等人");
    }

    #[test]
    fn 文件_归一了再比_仓库外面的写完整路径才算() {
        let root = std::env::temp_dir().join(format!("kuai-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (repo, other) = (root.join("repo"), root.join("other"));
        for dir in [repo.join("docs/a"), repo.join("src"), other.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docs = [rule(On::Edit, "docs/**", Do::Allow)];
        let ask = |rules: &[Rule], paths: &[&str]| {
            let spots: Vec<Spot> = (paths.iter())
                .map(|path| spot(&repo, &repo, path))
                .collect::<Option<_>>()?;
            edit(rules, &root, &spots).map(|judged| judged.allow)
        };
        assert_eq!(ask(&docs, &["docs/new.md"]), Some(true));
        assert_eq!(ask(&docs, &["docs/a/b/c.md", "./docs/x.md"]), Some(true));
        let full = repo.join("docs").join("x.md");
        assert_eq!(ask(&docs, &[&full.to_string_lossy()]), Some(true));
        assert_eq!(ask(&docs, &["docs/../src/x.rs"]), None);
        assert_eq!(ask(&docs, &["docs/a/../../src/x.rs"]), None);
        assert_eq!(ask(&docs, &["docs/x.md", "src/x.rs"]), None);
        assert_eq!(ask(&docs, &["~/docs/x.md"]), None);
        // 仓库外面的：`*` 不算，写了完整路径的才算
        let all = [rule(On::Edit, "*", Do::Allow)];
        assert_eq!(ask(&all, &["src/x.rs"]), Some(true));
        assert_eq!(ask(&all, &["../other/x"]), None);
        assert_eq!(ask(&all, &[&other.join("x").to_string_lossy()]), None);
        let outside = format!("{}/*", other.to_string_lossy());
        let outside = [rule(On::Edit, &outside, Do::Allow)];
        assert_eq!(ask(&outside, &["../other/x"]), Some(true));
        assert_eq!(
            ask(&[rule(On::Edit, "~/other/*", Do::Allow)], &["../other/x"]),
            Some(true)
        );
        assert_eq!(ask(&outside, &["src/x.rs"]), None);
        // 改了等于能运行命令的要写明
        for path in [
            ".git/hooks/pre-commit",
            "sub/.GIT/hooks/x",
            ".claude/settings.json",
            ".claude/settings.local.json",
            ".claude/hooks/a.sh",
            ".mcp.json",
            ".codex/config.toml",
            "opencode.json",
            "opencode.jsonc",
            ".opencode/plugin/a.ts",
            ".husky/pre-commit",
            ".vscode/tasks.json",
            ".cursor/mcp.json",
        ] {
            assert_eq!(ask(&all, &[path]), None, "{path}");
            assert_eq!(ask(&all, &["src/x.rs", path]), None, "{path}");
        }
        for path in [
            ".claude/skills/a/SKILL.md",
            ".claude/worktrees/a/src/x.rs",
            ".github/workflows/ci.yml",
            ".gitignore",
            "src/settings.json",
        ] {
            assert_eq!(ask(&all, &[path]), Some(true), "{path}");
        }
        for (pattern, path) in [
            (".git/info/*", ".git/info/exclude"),
            (".vscode/*", ".vscode/tasks.json"),
            (".claude/*", ".claude/settings.json"),
            (".mcp.json", ".mcp.json"),
        ] {
            assert_eq!(
                ask(&[rule(On::Edit, pattern, Do::Allow)], &[path]),
                Some(true)
            );
        }
        // 拒绝的不看先后，仓库外面的也管
        let mut guarded = vec![
            rule(On::Edit, "*", Do::Allow),
            rule(On::Edit, "~/other/*", Do::Allow),
            rule(On::Edit, "*.env", Do::Deny),
        ];
        for _ in 0..guarded.len() {
            guarded.rotate_left(1);
            assert_eq!(ask(&guarded, &["a.env"]), Some(false));
            assert_eq!(ask(&guarded, &["src/x.rs", "a.env"]), Some(false));
            assert_eq!(ask(&guarded, &["../other/a.env"]), Some(false));
            assert_eq!(ask(&guarded, &["../other/a.txt"]), Some(true));
        }
        // 没有规则的那几个不影响拒绝
        assert_eq!(ask(&guarded[..1], &["src/x.rs", "a.env"]).is_some(), true);
        // NTFS 上写着像另一个文件的
        #[cfg(windows)]
        for path in ["a.env::$DATA", "a.env:x", "a.env.", "a.env ", "docs./x"] {
            assert_eq!(ask(&guarded, &[path]), None, "{path}");
        }
        // 仓库里指到外面去的链接
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, repo.join("docs/out")).unwrap();
            assert_eq!(ask(&docs, &["docs/out/x"]), None);
            assert_eq!(ask(&docs, &["docs/out/../x"]), None);
            std::os::unix::fs::symlink(root.join("none"), repo.join("docs/gone")).unwrap();
            assert_eq!(ask(&docs, &["docs/gone"]), None);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 网址_默认只比主机名() {
        let ask =
            |pattern: &str, url: &str| web(&[rule(On::Web, pattern, Do::Allow)], url).is_some();
        assert!(ask(
            "docs.example.com",
            "https://docs.example.com/guide?a=1"
        ));
        assert!(ask(
            "https://docs.example.com/",
            "https://Docs.Example.com:443/guide"
        ));
        assert!(ask("*.example.com", "http://a.example.com"));
        assert!(ask(
            "docs.example.com/guide*",
            "https://docs.example.com/guide/x"
        ));
        assert!(!ask(
            "docs.example.com/guide*",
            "https://docs.example.com/other"
        ));
        assert!(ask("localhost:3000", "http://localhost:3000/x"));
        assert!(!ask("localhost:3000", "http://localhost:22/x"));
        for url in [
            "https://evil.com/docs.example.com",
            "https://docs.example.com.evil.com/",
            "https://docs.example.com@evil.com/",
            "https://evil.com\\@docs.example.com/",
            "https://evil.com#docs.example.com",
            "file:///docs.example.com",
            "docs.example.com",
        ] {
            assert!(!ask("docs.example.com", url), "{url}");
        }
        assert!(!ask(
            "docs.example.com/a/*",
            "https://docs.example.com/a/../b"
        ));
        assert!(!ask(
            "docs.example.com/a/*",
            "https://docs.example.com/a/%2e%2e/b"
        ));
        // 拒绝的不看先后
        let rules = [
            rule(On::Web, "*.example.com", Do::Allow),
            rule(On::Web, "pay.example.com", Do::Deny),
        ];
        let said = |url: &str| web(&rules, url).map(|judged| judged.allow);
        assert_eq!(said("https://pay.example.com/x"), Some(false));
        assert_eq!(said("https://a.example.com/x"), Some(true));
    }

    #[test]
    fn 提问_包含就算_折了行的也认() {
        let rules = [
            rule(On::Command, "*", Do::Allow),
            rule(On::Question, "是否提交", Do::First),
            rule(On::Question, "which * branch", Do::First),
        ];
        assert_eq!(question(&rules, "测试通过了，是否 提交？"), Some(1));
        assert_eq!(question(&rules, "测试通过了，是否\n提交？"), Some(1));
        assert_eq!(question(&rules, "which target branch?"), Some(2));
        assert_eq!(question(&rules, "删除吗"), None);
    }

    #[test]
    fn 通配符() {
        assert!(fits("*", "") && fits("a*", "a") && fits("a*b*c", "axxbyyc"));
        assert!(fits("*ab", "aab") && !fits("a", "ab") && !fits("a*b", "a"));
        assert!(!fits("[a]?", "a1") && fits("[a]?", "[a]?"));
    }
}
