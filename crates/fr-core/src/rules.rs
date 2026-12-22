//! 定时任务的收场规则（[`crate::tasks::Task::rules`]）：等人回答等多久、额度用完了怎么办、没成的再跑
//! 几次，和自动回答。
//!
//! 自动回答只照用户逐条写明的来，拿不准的一律等人。命令先照 shell 的写法拆成几段（[`split`]），每段都有
//! 规则允许才允许：不然 `npm install*` 会放过 `npm install x && rm -rf ~`。不知道命令交给哪个 shell，
//! 几种 shell 读法不一样的写法都算拆不清。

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
    /// 自动回答：自上而下，第一条对上的算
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

/// 几样东西各自找规则：有一样没有规则的等人；有一样拒绝就是拒绝。
fn judge<T>(
    rules: &[Rule],
    on: On,
    parts: impl IntoIterator<Item = T>,
    fits: impl Fn(&Rule, &T) -> bool,
) -> Option<Judged> {
    let mut judged = Judged {
        allow: true,
        by: Vec::new(),
    };
    let mut any = false;
    for part in parts {
        any = true;
        let at = (rules.iter()).position(|rule| rule.on == on && fits(rule, &part))?;
        judged.allow &= rules[at].r#do == Do::Allow;
        if !judged.by.contains(&at) {
            judged.by.push(at);
        }
    }
    any.then_some(judged)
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
    // 一字不差地写明了的，不用拆
    let whole = (rules.iter()).position(|rule| {
        rule.on == On::Command && !rule.r#match.contains('*') && rule.r#match == line.trim()
    });
    let Some(parts) = split(line, windows) else {
        return whole.map(|at| Judged {
            allow: rules[at].r#do == Do::Allow,
            by: vec![at],
        });
    };
    let judged = judge(rules, On::Command, parts, |rule, part| {
        // 真正运行的在后面：通配符盖住了它，拿不准
        let blind = rule.r#do == Do::Allow && rule.r#match.contains('*') && carries(part);
        !blind && fits(&tight(&rule.r#match), part)
    });
    judged.or_else(|| {
        whole.map(|at| Judged {
            allow: rules[at].r#do == Do::Allow,
            by: vec![at],
        })
    })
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

/// 后面跟着别的命令的程序。
const CARRIERS: &[&str] = &[
    "sudo",
    "doas",
    "su",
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
    "trap",
    "flock",
    "runas",
    "systemd-run",
    "nohup",
    "time",
    "timeout",
    "nice",
    "ionice",
    "stdbuf",
    "setsid",
    "chroot",
    "unshare",
    "strace",
    "watch",
    "parallel",
    "script",
    "start",
    "call",
    "iex",
    "icm",
    "saps",
    "sal",
    "nal",
    "set-alias",
    "new-alias",
    "invoke-expression",
    "invoke-command",
    "start-process",
];

/// 这一段要运行的是参数里的另一条命令（`sudo rm`、`sh -c "…"`、`find -exec`），或者前面设了环境变量
/// （`PATH=… npm test`）。
fn carries(part: &str) -> bool {
    let mut words = part.split(' ');
    let Some(first) = words.next() else {
        return false;
    };
    let assigns = first.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_+$:".contains(c))
    });
    if assigns {
        return true;
    }
    let name = bare(first);
    CARRIERS.contains(&name.as_str())
        || match name.as_str() {
            "find" | "fd" => words.map(bare).any(|word| {
                ["-exec", "-ok", "-delete", "-x"]
                    .iter()
                    .any(|at| word.starts_with(at))
            }),
            // `git -c alias.x='!…' x`
            "git" => words.map(bare).any(|word| {
                word == "-c" || word.starts_with("--config-env") || word.starts_with("--exec-path")
            }),
            _ => false,
        }
}

/// 一个词去掉引号、目录、`.exe`，写成小写。
fn bare(word: &str) -> String {
    let plain: String = word.chars().filter(|c| !"'\"".contains(*c)).collect();
    let name = plain.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_lowercase();
    match name.strip_suffix(".exe") {
        Some(name) => name.to_string(),
        None => name,
    }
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
            // cmd 的转义
            '^' if windows && next.is_none_or(|next| "'\"\n".contains(next)) => return None,
            // PowerShell 的多行字符串
            '@' if windows && next.is_some_and(|next| "'\"".contains(next)) => return None,
            '$' if next.is_some_and(|next| "({['\"".contains(next)) => return None,
            '`' | '(' | ')' | '{' | '}' | '<' => return None,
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
    let full = real(&cwd.join(path))?;
    let inside = (full.strip_prefix(real(root)?).ok())
        .map(slashed)
        .filter(|inside| !inside.is_empty());
    Some(Spot {
        full: slashed(&full),
        inside,
    })
}

/// `dir` 是不是 `root` 或它里面的。
pub fn within(root: &Path, dir: &str) -> bool {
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

/// 要改 `spots`：都有规则的是 Some。相对的写法只对仓库里的；指到仓库外面的，规则写的是完整路径才算。
pub fn edit(rules: &[Rule], home: &Path, spots: &[Spot]) -> Option<Judged> {
    judge(rules, On::Edit, spots, |rule, spot| {
        let pattern = rule.r#match.as_str();
        // 改 `.git` 里的等于能运行命令，写明了才算
        let hidden = |text: &str| {
            text.split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
        };
        if rule.r#do == Do::Allow && hidden(&spot.full) && !pattern.to_lowercase().contains(".git")
        {
            return false;
        }
        match absolute(pattern, home) {
            Some(pattern) => fits(&pattern, &spot.full),
            None => (spot.inside.as_ref()).is_some_and(|inside| {
                let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
                fits(&slashed(pattern), inside)
            }),
        }
    })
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
    judge(rules, On::Web, [()], |rule, ()| {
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
    })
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

    #[test]
    fn 自上而下第一条算_有一段拒绝就拒绝() {
        let mut rules = vec![rule(On::Command, "npm publish*", Do::Deny)];
        rules.extend(allow(&["npm *", "sudo*"]));
        rules.push(rule(On::Command, "sudo *", Do::Deny));
        let judged = command(&rules, "npm publish --dry-run", false).unwrap();
        assert_eq!(
            judged,
            Judged {
                allow: false,
                by: vec![0]
            }
        );
        let judged = command(&rules, "npm test && npm publish", false).unwrap();
        assert_eq!(
            judged,
            Judged {
                allow: false,
                by: vec![1, 0]
            }
        );
        // 拒绝的不怕看不清后面是什么
        let judged = command(&rules, "sudo rm x", false).unwrap();
        assert_eq!(
            judged,
            Judged {
                allow: false,
                by: vec![3]
            }
        );
        // 别的种类的规则不管命令
        assert_eq!(
            command(&[rule(On::Edit, "*", Do::Allow)], "ls", false),
            None
        );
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
        // `.git` 里的要写明
        assert_eq!(ask(&all, &[".git/hooks/pre-commit"]), None);
        assert_eq!(
            ask(
                &[rule(On::Edit, ".git/info/*", Do::Allow)],
                &[".git/info/exclude"]
            ),
            Some(true)
        );
        // 拒绝的写在前面
        let guarded = [
            rule(On::Edit, "*.env", Do::Deny),
            rule(On::Edit, "*", Do::Allow),
        ];
        assert_eq!(ask(&guarded, &["a.env"]), Some(false));
        assert_eq!(ask(&guarded, &["src/x.rs", "a.env"]), Some(false));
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
