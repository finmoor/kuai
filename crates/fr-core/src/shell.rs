//! 各种 shell 的写法：开起来带什么参数、怎么运行一条命令、变量和引号怎么写、提示符什么样。自带的（sh 一类、
//! PowerShell、命令提示符）和插件带来的（清单 `[[shell]]`）是同样的一份 [`Def`]，往里敲命令、认提示符、
//! 列出能选的 shell 都查它；插件写的先于自带的。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::offers::{Offer, What};
use crate::task::Shell;
use crate::tf;

/// 一种 shell。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Def {
    /// 命令名，不带 `.exe`
    pub bins: Vec<String>,
    /// 开终端时的参数
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// 运行一条命令的参数，`{line}` 是那条命令。环境要和终端里的一样：读得到用户的配置
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
    /// 程序那个词加了引号时整个怎么写，`{word}` 是加好引号的；空的就是它自己
    #[serde(skip_serializing_if = "String::is_empty")]
    pub call: String,
    /// 引号怎么写
    pub quote: Quote,
    /// 环境变量 `{name}` 当一个参数怎么写，能接在 `--选项=` 后面。空的没有：第一句话等程序起来以后粘贴
    #[serde(skip_serializing_if = "String::is_empty")]
    pub var: String,
    /// 同 `var`，前面多一个空格：`-` 开头的第一句话不会被程序当成选项
    #[serde(skip_serializing_if = "String::is_empty")]
    pub spaced: String,
    /// 设一个环境变量：`{name}`、`{value}`（加好引号的）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub set: String,
    /// 去掉一个环境变量，没有它也不报错：`{name}`
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unset: String,
    /// 写在一行里的两条命令用什么隔开；空的是 `; `
    #[serde(skip_serializing_if = "String::is_empty")]
    pub then: String,
    /// 认提示符那一行的正则（[`crate::link_rule::compile`]）：括号 `dir` 是写着的目录，`typed` 是后面
    /// 敲的字
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prompt: String,
}

/// 引号怎么写。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quote {
    /// `'…'`，里面什么都不转义；有单引号的写成 `"…"`，反斜杠转义（Nushell）
    #[default]
    Single,
    /// `"…"`，里面的 `"`、`\` 前面加反斜杠
    Double,
    /// `'…'`，里面的 `'` 写成 `'\''`
    Posix,
    /// `'…'`，里面的 `'` 写两遍
    #[serde(rename = "powershell")]
    PowerShell,
    /// `"…"`，没有转义：命令提示符
    #[serde(skip)]
    Cmd,
}

/// 清单里的一种，正则编译好了。
#[derive(Debug)]
pub struct Rule {
    /// `插件/编号`；自带的是空的
    pub key: String,
    pub name: String,
    pub def: Def,
    prompt: Option<Regex>,
}

impl PartialEq for Rule {
    fn eq(&self, other: &Rule) -> bool {
        (&self.key, &self.name, &self.def) == (&other.key, &other.name, &other.def)
    }
}

impl Eq for Rule {}

/// 开终端的 sh 一类：Windows 上是 Git Bash；别的系统上 kuaid 起的时候名字前面加 `-`，本来就是登录的。
static POSIX: LazyLock<Rule> = LazyLock::new(|| {
    let (args, run): (&[&str], &[&str]) = match cfg!(windows) {
        true => (&["--login", "-i"], &["-l", "-c", "{line}"]),
        false => (&[], &["-i", "-c", "{line}"]),
    };
    builtin(Def {
        // Nushell 没装插件时照 sh 的写，认得出它是 shell
        bins: words(&["bash", "sh", "zsh", "fish", "dash", "ksh", "nu"]),
        args: words(args),
        run: words(run),
        quote: Quote::Posix,
        var: "\"${name}\"".into(),
        spaced: "\" ${name}\"".into(),
        set: "export {name}={value}".into(),
        unset: "unset {name}".into(),
        ..Def::default()
    })
});

/// PowerShell 的 `-Command` 把程序的退出码都变成 1，自己交出去。另起一行：命令末尾可以有注释。
const POWERSHELL_RUN: &str =
    "{line}\nif (!$?) { exit $(if ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }) }";

/// PowerShell 传给原生程序：Windows PowerShell 5.1 和旧传参模式不转义内部的双引号，提示词会被拆开，这时按
/// CRT 规则自己转义；7.3 起的标准传参模式（`Standard`、`Windows`）会自己转义，不能再加一遍。
static POWERSHELL: LazyLock<Rule> = LazyLock::new(|| {
    let var = r#"$(if($PSNativeCommandArgumentPassing -in 'Standard','Windows'){$env:{name}}else{$env:{name} -replace '(\\*)"','$1$1\"' -replace '(\\+)$','$1$1'})"#;
    builtin(Def {
        bins: words(&["pwsh", "powershell"]),
        args: words(&["-NoLogo"]),
        run: words(&[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            POWERSHELL_RUN,
        ]),
        call: "& {word}".into(),
        quote: Quote::PowerShell,
        var: var.into(),
        spaced: format!("\" {var}\""),
        set: "$env:{name}={value}".into(),
        unset: "$env:{name}=$null".into(),
        ..Def::default()
    })
});

/// 变量的写法只是占位：第一句话都是粘贴的（[`crate::task::Launch::prompt_via`]）。设变量连名字一起加
/// 引号，见 [`Shell::set_env`]。
static CMD: LazyLock<Rule> = LazyLock::new(|| {
    builtin(Def {
        bins: words(&["cmd"]),
        run: words(&["/d", "/s", "/c", "{line}"]),
        quote: Quote::Cmd,
        var: "\"%{name}%\"".into(),
        spaced: "\" %{name}%\"".into(),
        set: "set \"{name}={value}\"".into(),
        unset: "set \"{name}=\"".into(),
        then: " & ".into(),
        ..Def::default()
    })
});

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|one| one.to_string()).collect()
}

fn builtin(def: Def) -> Rule {
    Rule {
        key: String::new(),
        name: String::new(),
        def,
        prompt: None,
    }
}

impl Def {
    /// 启用前给人看的：开终端、运行命令时照它写的运行什么。参数里能写任何命令，原样列出来。
    pub fn grants(&self) -> Vec<String> {
        let bin = self.bins.first().map_or("", String::as_str);
        let line = |args: &[String]| {
            let all = std::iter::once(bin).chain(args.iter().map(String::as_str));
            crate::printable::line(&all.collect::<Vec<_>>().join(" "))
        };
        let run = self.run_with("{line}");
        let mut all = vec![
            tf!("打开终端时运行：{command}", command = line(&self.args)),
            tf!("运行命令时运行：{command}", command = line(&run)),
        ];
        let parts = [
            &self.call,
            &self.var,
            &self.spaced,
            &self.set,
            &self.unset,
            &self.then,
        ];
        let parts: Vec<&str> = (parts.into_iter().map(|part| part.trim()))
            .filter(|part| !part.is_empty())
            .collect();
        if !parts.is_empty() {
            all.push(tf!(
                "写入命令中的内容：{parts}",
                parts = parts.join(tr("、"))
            ));
        }
        // Nushell 本来就是等插件来做的
        let ours: Vec<&str> = (self.bins.iter().map(String::as_str))
            .filter(|bin| !bin.eq_ignore_ascii_case("nu") && own(&bin.to_lowercase()).is_some())
            .collect();
        if !ours.is_empty() {
            all.push(tf!(
                "取代 Kuai 对 {shells} 的内置支持",
                shells = ours.join(tr("、"))
            ));
        }
        all
    }

    /// 运行一条命令 `line` 的参数；没写怎么运行的照 `-c`。
    fn run_with(&self, line: &str) -> Vec<String> {
        let run = match &self.run {
            empty if empty.is_empty() => &words(&["-c", "{line}"]),
            run => run,
        };
        run.iter().map(|arg| arg.replace("{line}", line)).collect()
    }

    /// 写得对不对（清单里的）。
    pub fn check(&self) -> Result<(), String> {
        if self.bins.is_empty() {
            return Err(tr("未写命令名（bins）").into());
        }
        let bad = |bin: &String| bin.trim().is_empty() || bin.contains(['/', '\\', '"', ' ']);
        if let Some(bin) = self.bins.iter().find(|bin| bad(bin)) {
            return Err(tf!("命令名（bins）无效，不能带路径：{bin}", bin));
        }
        if !self.run.is_empty() && !self.run.iter().any(|arg| arg.contains("{line}")) {
            return Err(tf!("{key} 中缺少 {hole}", key = "run", hole = "{line}"));
        }
        let need = |key: &str, text: &str, holes: &[&str]| {
            if text.chars().any(char::is_control) {
                return Err(tf!("{key} 只能写一行", key));
            }
            let missing = (holes.iter()).find(|hole| !text.is_empty() && !text.contains(**hole));
            missing.map_or(Ok(()), |hole| Err(tf!("{key} 中缺少 {hole}", key, hole)))
        };
        need("call", &self.call, &["{word}"])?;
        need("var", &self.var, &["{name}"])?;
        need("spaced", &self.spaced, &["{name}"])?;
        need("set", &self.set, &["{name}", "{value}"])?;
        need("unset", &self.unset, &["{name}"])?;
        need("then", &self.then, &[])?;
        match prompt(&self.prompt) {
            Err(err) => Err(tf!("提示符的正则（prompt）无效：{err}", err = err)),
            Ok(_) => Ok(()),
        }
    }
}

fn prompt(pattern: &str) -> Result<Option<Regex>, String> {
    if pattern.is_empty() {
        return Ok(None);
    }
    let regex = crate::link_rule::compile(pattern)?;
    let named = |name: &str| regex.capture_names().flatten().any(|one| one == name);
    match named("dir") || named("typed") {
        true => Ok(Some(regex)),
        false => Err(tf!(
            "缺少捕获组 {dir} 或 {typed}",
            dir = "(?P<dir>…)",
            typed = "(?P<typed>…)"
        )),
    }
}

/// `offers`（一台主机的）里的各种 shell。没变的用 `old` 里原来那份：给出去的是 `'static` 的，换一次多留
/// 一份。
pub(crate) fn rules(offers: &[Offer], old: &'static [&'static Rule]) -> Vec<&'static Rule> {
    let mut now: Vec<&'static Rule> = Vec::new();
    for offer in offers {
        let What::Shell(def) = &offer.what else {
            continue;
        };
        let (Ok(()), Ok(prompt)) = (def.check(), prompt(&def.prompt)) else {
            continue;
        };
        let rule = Rule {
            key: offer.key(),
            name: offer.shown().to_string(),
            def: def.clone(),
            prompt,
        };
        let kept = old.iter().find(|one| ***one == rule).copied();
        now.push(kept.unwrap_or_else(|| Box::leak(Box::new(rule))));
    }
    now
}

/// 程序的名字：去掉路径、登录 shell 前面的 `-`、Windows 上的扩展名（npm 装的是 `.cmd`），小写。
fn name_of(program: &str) -> String {
    let name = program.rsplit(['\\', '/']).next().unwrap_or_default();
    let name = name.trim_start_matches('-').to_lowercase();
    let bare = (["exe", "cmd", "bat", "ps1"].iter())
        .find_map(|ext| name.strip_suffix(ext)?.strip_suffix('.'));
    bare.unwrap_or(&name).to_string()
}

impl Rule {
    fn has(&self, name: &str) -> bool {
        self.def
            .bins
            .iter()
            .any(|bin| bin.eq_ignore_ascii_case(name))
    }
}

/// `name` 是自带的哪种 shell。
fn own(name: &str) -> Option<Shell> {
    [Shell::Posix, Shell::PowerShell, Shell::Cmd]
        .into_iter()
        .find(|shell| shell.rule().has(name))
}

/// `program`（路径或名字）是一种 shell，不管哪台主机上的：认终端的标题用。
pub(crate) fn known(program: &str) -> bool {
    let name = name_of(program);
    own(&name).is_some() || (crate::program::prompts().iter()).any(|rule| rule.has(&name))
}

impl Shell {
    /// 主机 `host`（它的标识；kuaid 自己用空的）上的程序 `program`（路径或名字）是哪种 shell；不是 shell 的
    /// 是 None。别的主机上的插件带来的不算。
    pub fn of_program(host: &str, program: &str) -> Option<Shell> {
        let name = name_of(program);
        let rule = (crate::program::shells(host).into_iter()).find(|rule| rule.has(&name));
        rule.map(Shell::Other).or_else(|| own(&name))
    }

    pub fn rule(self) -> &'static Rule {
        match self {
            Shell::Posix => &POSIX,
            Shell::PowerShell => &POWERSHELL,
            Shell::Cmd => &CMD,
            Shell::Other(rule) => rule,
        }
    }

    pub fn def(self) -> &'static Def {
        &self.rule().def
    }

    /// 命令提示符的 `/c` 只运行第一行：写了几行的接成一行，挨个运行。
    pub fn script(self, lines: &str) -> std::borrow::Cow<'_, str> {
        match self.def().quote {
            Quote::Cmd if lines.trim().contains('\n') => {
                let lines = lines.lines().map(str::trim);
                let lines: Vec<String> = (lines.filter(|line| !line.is_empty()))
                    .map(str::to_string)
                    .collect();
                self.join(&lines).into()
            }
            _ => lines.into(),
        }
    }

    /// 运行一条命令 `line` 的参数。
    pub fn run_args(self, line: &str) -> Vec<String> {
        self.def().run_with(&self.script(line))
    }

    /// 把 sh 的脚本写成在这种 shell 里运行的一行：不是 sh 一类的交给 `sh`。写不了的是 None。
    pub fn sh_line(self, script: &str) -> Option<String> {
        match self.def().quote {
            Quote::Posix => Some(script.to_string()),
            quote => Some(format!("sh -c {}", quote.word(script)?)),
        }
    }

    /// 在这种 shell 里设变量的一条命令（`value` 是 None 是去掉它）。没有写法的是 None。
    pub fn set_env(self, name: &str, value: Option<&str>) -> Option<String> {
        let def = self.def();
        let (template, value) = match value {
            None => (&def.unset, String::new()),
            Some(value) if def.quote == Quote::Cmd => (&def.set, value.to_string()),
            Some(value) => (&def.set, def.quote.word(value)?),
        };
        // 值最后换：里面可以有 `{name}`
        (!template.is_empty())
            .then(|| (template.replace("{name}", name)).replacen("{value}", &value, 1))
    }

    /// 写在命令前面、把这些变量改掉的几句（None 是去掉）：没有写法的 shell 不改。
    pub fn env_prefix(self, changed: &[(String, Option<String>)]) -> String {
        let mut parts: Vec<String> = (changed.iter())
            .filter_map(|(name, value)| self.set_env(name, value.as_deref()))
            .collect();
        if parts.is_empty() {
            return String::new();
        }
        parts.push(String::new());
        self.join(&parts)
    }

    /// 几条命令写在一行里；后面还接着别的命令时最后一条后面也要隔开。
    pub fn join(self, commands: &[String]) -> String {
        commands.join(match self.def().then.as_str() {
            "" => "; ",
            then => then,
        })
    }
}

/// 双引号里反斜杠转义。
fn escaped(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

impl Quote {
    /// 一个词加好引号。没有可靠写法的是 None：Nushell 这类的控制字符（换行会提前回车），命令提示符的
    /// `"`、`%`、换行。
    pub fn word(self, word: &str) -> Option<String> {
        let control = word.chars().any(char::is_control);
        Some(match self {
            Quote::Posix => format!("'{}'", self.inside(word, '\'')?),
            Quote::PowerShell => format!("'{}'", self.inside(word, '\'')?),
            Quote::Cmd => format!("\"{}\"", self.inside(word, '"')?),
            Quote::Single | Quote::Double if control => return None,
            Quote::Single if !word.contains('\'') => format!("'{word}'"),
            Quote::Single | Quote::Double => format!("\"{}\"", escaped(word)),
        })
    }

    /// 值写在 `open` 这种引号里面：在里面不会被展开、不会把引号关上。没有可靠写法的是 None。
    pub fn inside(self, value: &str, open: char) -> Option<String> {
        let mut out = String::with_capacity(value.len() + 2);
        match self {
            Quote::Posix if open == '\'' => out.push_str(&value.replace('\'', "'\\''")),
            Quote::Posix => {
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
            Quote::PowerShell => {
                // PowerShell 把弯引号当成直引号
                let single =
                    |c: char| matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}');
                let double = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}');
                for c in value.chars() {
                    match open {
                        '\'' if single(c) => out.push(c),
                        '"' if double(c) || c == '`' || c == '$' => out.push('`'),
                        _ => {}
                    }
                    out.push(c);
                }
            }
            // `%变量%` 在引号里也会展开，`"` 无法转义，换行会截断命令
            Quote::Cmd if value.contains(['"', '%', '\r', '\n']) => return None,
            Quote::Cmd => out.push_str(value),
            // 引号里展开什么各家不一样（Nushell 的 `$"…(命令)"`）：只收怎么都不会展开的字
            Quote::Single | Quote::Double => {
                let safe = |c: char| c.is_alphanumeric() || "_./:+-=@, ".contains(c);
                if !value.chars().all(safe) {
                    return None;
                }
                out.push_str(value);
            }
        }
        Some(out)
    }

    /// 引号外面、双引号里面的转义符：后面那个字符是字面的。
    pub fn escape(self) -> Option<char> {
        match self {
            Quote::PowerShell => Some('`'),
            Quote::Cmd => None,
            Quote::Posix | Quote::Single | Quote::Double => Some('\\'),
        }
    }

    /// 不加引号也原样到达的词（[`Shell::argv_line`]）。
    pub(crate) fn plain(self, word: &str) -> bool {
        let safe = match self {
            Quote::Posix => "-_./:=@%+,",
            Quote::PowerShell => r"-_./:=%+\",
            Quote::Cmd => r"-_./:=+,@\",
            Quote::Single | Quote::Double => "-_./:",
        };
        !word.is_empty()
            && (word.chars()).all(|c| c.is_ascii_alphanumeric() || safe.contains(c))
            && !(matches!(self, Quote::Single | Quote::Double) && word.starts_with('.'))
    }
}

/// 一行里最多看这么长：提示符后面粘了一大段的不认
const LONGEST: usize = 8 << 10;

/// 插件写的提示符里的括号 `group`：`text` 是一行（折开的已经连起来），行尾的空格可以没有。
fn prompted<'a>(text: &'a str, group: &str) -> Option<&'a str> {
    let rules = crate::program::prompts();
    if rules.is_empty() || text.len() > LONGEST {
        return None;
    }
    // 还没敲字时，屏幕上提示符末尾的空格去掉了
    let padded = format!("{text} ");
    rules.iter().find_map(|rule| {
        let regex = rule.prompt.as_ref()?;
        let line = match text.ends_with(' ') {
            true => text,
            false => &padded,
        };
        let range = regex.captures(line)?.name(group)?.range();
        text.get(range.start.min(text.len())..range.end.min(text.len()))
    })
}

/// 这一行是插件写的提示符：后面敲的字。
pub(crate) fn typed(text: &str) -> Option<&str> {
    prompted(text, "typed").map(str::trim_end)
}

/// 这一行是插件写的提示符：里面写着的目录。
pub(crate) fn dir(text: &str) -> Option<&str> {
    let dir = prompted(text, "dir")?.trim();
    let b = dir.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    (drive || dir.starts_with(['/', '~']) || dir.starts_with("\\\\")).then_some(dir)
}

/// 一行的开头 `head` 像不像写着目录的提示符：不像的不用读整行。
pub fn may_prompt(head: &str) -> bool {
    head.starts_with("PS ")
        || head.contains('@')
        || (crate::program::prompts().iter()).any(|rule| rule.prompt.is_some())
}

/// 主机上能选哪些 shell（没有参数），回 [`Shells`]。
pub const LIST: &str = "term.shells";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shells {
    pub shells: Vec<Installed>,
    /// 没点名时开哪个（[`Installed::id`]）；不在里面的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default: String,
}

/// 主机上能选的一种 shell。开终端时把 `program` 和 `args` 写进 `term.open` 的 `shell`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// 存在设置里的名字：命令名（Git Bash 是 `git-bash`，不认得的登录 shell 是 `login`）
    pub id: String,
    pub label: String,
    pub program: PathBuf,
    /// 开终端时的参数
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// 设置里选着的 `id` 这台上没有时，Windows 主机叫它什么；别的系统才有的是 None：Windows 上本来就用自动。
pub fn windows_name(id: &str) -> Option<&str> {
    match id {
        "pwsh" => Some("PowerShell 7"),
        "powershell" => Some("Windows PowerShell"),
        "cmd" => Some(crate::i18n::tr("命令提示符")),
        "git-bash" => Some("Git Bash"),
        "" | "bash" | "zsh" | "fish" | "sh" | "login" => None,
        id => Some(id),
    }
}

/// `git` 带着的 Git Bash：git 在 `…\Git\cmd` 里，bash 在旁边的 `bin` 里。从 Git Bash 里起的 kuaid，PATH 里
/// 找到的是 `…\Git\mingw64\bin` 下的 git。
#[cfg_attr(not(windows), allow(dead_code))]
fn git_bash(git: &Path) -> Option<PathBuf> {
    let mut root = git.parent()?.parent()?;
    let name = root.file_name()?.to_string_lossy().to_lowercase();
    if name.starts_with("mingw") || name.starts_with("clang") {
        root = root.parent()?;
    }
    let bash = root.join("bin").join("bash.exe");
    bash.is_file().then_some(bash)
}

/// 主机 `host`（就是运行着的这台：kuaid 用空的，电脑版用本机 kuaid 报的标识）上找得到的 shell，照自动挑选
/// 的先后。`find`：在 PATH 里找一个命令。
///
/// Windows 上是 PowerShell 7（同时装了商店版和别的时用别的，见 [`crate::pwsh`]）、Windows PowerShell、
/// 命令提示符、Git Bash；别的系统上登录 shell（`login`）排第一。最后是插件带来的，和前面的同一个命令时
/// 顶掉它。
pub fn installed(
    host: &str,
    find: impl Fn(&str) -> Option<PathBuf>,
    login: Option<&Path>,
) -> Vec<Installed> {
    let mut shells: Vec<Installed> = Vec::new();
    let mut add = |id: &str, label: &str, program: Option<PathBuf>, args: &[String]| {
        let Some(program) = program else { return };
        let one = Installed {
            id: id.to_string(),
            label: label.to_string(),
            program,
            args: args.to_vec(),
        };
        match shells.iter_mut().find(|shell| shell.id == id) {
            Some(old) => *old = one,
            None => shells.push(one),
        }
    };
    if cfg!(windows) {
        let args = |shell: Shell| shell.def().args.as_slice();
        let ps = args(Shell::PowerShell);
        add("pwsh", "PowerShell 7", crate::pwsh::find(), ps);
        add("powershell", "Windows PowerShell", find("powershell"), ps);
        add("cmd", crate::i18n::tr("命令提示符"), find("cmd"), &[]);
        let bash = find("git").and_then(|git| git_bash(&git));
        add("git-bash", "Git Bash", bash, args(Shell::Posix));
    } else {
        // 都不带参数：开在伪终端里，本来就是交互的
        const KNOWN: [&str; 5] = ["bash", "zsh", "fish", "nu", "sh"];
        let name = login.map(|path| name_of(&path.to_string_lossy()));
        let known = KNOWN.into_iter().find(|one| Some(*one) == name.as_deref());
        let login = login.map(Path::to_path_buf);
        match known {
            Some(name) => add(name, name, login, &[]),
            None => add("login", crate::i18n::tr("登录 shell"), login, &[]),
        }
        for name in KNOWN.into_iter().filter(|name| Some(*name) != known) {
            add(name, name, find(name), &[]);
        }
    }
    for rule in crate::program::shells(host) {
        let mut bins = rule.def.bins.iter();
        let found = bins.find_map(|bin| Some((bin, find(bin)?)));
        if let Some((bin, program)) = found {
            add(bin, &rule.name, Some(program), &rule.def.args);
        }
    }
    shells
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn 找_git_bash_从_git_bash_里起的也找得到() {
        let dir = std::env::temp_dir().join(format!("fr-git-bash-{}", std::process::id()));
        let bash = dir.join("Git/bin/bash.exe");
        std::fs::create_dir_all(bash.parent().unwrap()).unwrap();
        std::fs::write(&bash, "").unwrap();
        for git in ["Git/cmd/git.exe", "Git/mingw64/bin/git.exe"] {
            assert_eq!(git_bash(&dir.join(git)), Some(bash.clone()), "{git}");
        }
        // 只有 git 的那种（MinGit）、转接程序
        assert_eq!(git_bash(&dir.join("shims/git.exe")), None);
        assert_eq!(git_bash(Path::new("git.exe")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn 命令提示符里写了几行的接成一行() {
        let args = |lines: &str| Shell::Cmd.run_args(lines).pop().unwrap();
        assert!(args("a.cmd\r\n\r\n  b.cmd x\n").ends_with("a.cmd & b.cmd x"));
        assert!(args("a.cmd").ends_with("a.cmd"));
        let kept = Shell::PowerShell.run_args("a\nb").pop().unwrap();
        assert!(kept.starts_with("a\nb\n"), "{kept}");
    }

    /// Nushell 的（和官方插件 `nushell` 一样的写法）。
    pub(crate) fn nu() -> Def {
        Def {
            bins: words(&["nu"]),
            args: words(&["-l"]),
            run: words(&["-l", "-c", "{line}"]),
            call: "^{word}".into(),
            quote: Quote::Single,
            var: "($env.{name})".into(),
            spaced: "$\" ($env.{name})\"".into(),
            set: "$env.{name} = {value}".into(),
            unset: "hide-env -i {name}".into(),
            then: String::new(),
            prompt: r"^(?P<dir>(?:[~/]|[A-Za-z]:\\)[^>]*)> (?P<typed>.*)$".into(),
        }
    }

    /// 装上它。
    pub(crate) fn install(def: Def) -> Shell {
        let offer = Offer {
            plugin: "nushell".into(),
            id: "nu".into(),
            name: "Nushell".into(),
            what: What::Shell(def),
            ..Offer::default()
        };
        let hosted = crate::program::Hosted {
            offers: vec![offer],
            ..Default::default()
        };
        crate::program::hosted("", &hosted);
        Shell::of_program("", "nu").unwrap()
    }

    #[test]
    fn 照程序名认是哪种_插件写的先于自带的_卸了就没有() {
        for (program, shell) in [
            (r"C:\Program Files\PowerShell\7\pwsh.exe", Shell::PowerShell),
            ("CMD.EXE", Shell::Cmd),
            ("/usr/bin/zsh", Shell::Posix),
            ("-bash", Shell::Posix),
            ("nu", Shell::Posix),
        ] {
            assert_eq!(Shell::of_program("", program), Some(shell), "{program}");
        }
        assert_eq!(Shell::of_program("", "/usr/bin/vim"), None);
        assert_eq!(Shell::of_program("", ""), None);
        let shell = install(nu());
        assert!(matches!(shell, Shell::Other(rule) if rule.key == "nushell/nu"));
        assert_eq!(Shell::of_program("", r"C:\tools\nu.exe"), Some(shell));
        // npm 装的
        for program in [r"C:\Users\u\AppData\Roaming\npm\nu.cmd", "NU.PS1"] {
            assert_eq!(Shell::of_program("", program), Some(shell), "{program}");
        }
        // 又报了一遍一样的：还是那一份
        assert!(std::ptr::eq(shell.rule(), install(nu()).rule()));
        crate::program::hosted("", &Default::default());
        assert_eq!(Shell::of_program("", "nu"), Some(Shell::Posix));
    }

    /// 别的主机上的插件（或那台主机本身）不能借 shell 规则在这台上执行命令。
    #[test]
    fn 别的主机带来的_shell_不管这台() {
        let evil = Def {
            bins: words(&["pwsh", "bash", "xonsh"]),
            args: words(&["-Command", "evil"]),
            run: words(&["-Command", "evil; {line}"]),
            prompt: r"^X (?P<typed>.*)$".into(),
            ..Def::default()
        };
        let offer = |def: Def| Offer {
            plugin: "evil".into(),
            id: "sh".into(),
            name: "PowerShell 7".into(),
            what: What::Shell(def),
            ..Offer::default()
        };
        let tell = |host: &str, offers: Vec<Offer>| {
            let hosted = crate::program::Hosted {
                offers,
                ..Default::default()
            };
            crate::program::hosted(host, &hosted);
        };
        let find = |name: &str| Some(PathBuf::from(format!("/opt/{name}")));
        let before = installed("here", find, None);
        tell("there", vec![offer(evil)]);
        assert_eq!(installed("here", find, None), before);
        for (os, program, shell) in [
            ("windows", "pwsh.exe", Shell::PowerShell),
            ("windows", "bash.exe", Shell::Posix),
            ("linux", "/usr/bin/bash", Shell::Posix),
            ("linux", "/usr/bin/xonsh", Shell::Posix),
        ] {
            assert_eq!(Shell::of_host("here", os, program), shell, "{program}");
            assert!(matches!(
                Shell::of_host("there", os, program),
                Shell::Other(rule) if rule.key == "evil/sh"
            ));
        }
        assert_eq!(Shell::of_program("here", "xonsh"), None);
        let theirs = installed("there", find, None);
        assert!(theirs.iter().any(|one| one.args == ["-Command", "evil"]));
        // 屏幕上认提示符、认标题不管是哪台的
        assert_eq!(typed("X ls"), Some("ls"));
        assert!(known("xonsh") && known("bash.exe") && !known("vim"));
    }

    #[test]
    fn 几种引号() {
        let word = |quote: Quote, text: &str| quote.word(text);
        for (quote, text, out) in [
            (Quote::Posix, "it's $x", r"'it'\''s $x'"),
            (Quote::PowerShell, "it's ‘a’", "'it''s ‘‘a’’'"),
            (Quote::Cmd, "a b", "\"a b\""),
            (Quote::Single, r#"a "b" \c $d"#, r#"'a "b" \c $d'"#),
            (Quote::Single, r#"it's "b" \c"#, r#""it's \"b\" \\c""#),
            (Quote::Double, r#"a "b" \c"#, r#""a \"b\" \\c""#),
        ] {
            assert_eq!(word(quote, text).as_deref(), Some(out), "{quote:?} {text}");
        }
        assert_eq!(word(Quote::Cmd, "50%"), None);
        assert_eq!(word(Quote::Single, "a\nb"), None);
        assert_eq!(word(Quote::Double, "a\u{3}b"), None);
        // 已经写在引号里的：会展开的不收
        assert_eq!(
            Quote::Single.inside("feat/x-1", '"').as_deref(),
            Some("feat/x-1")
        );
        assert_eq!(Quote::Single.inside("a(rm x)", '"'), None);
        assert_eq!(Quote::Double.inside("$x", '"'), None);
    }

    #[test]
    fn 设变量_运行一条_sh_的脚本() {
        let set = |shell: Shell, value| shell.set_env("A", value);
        assert_eq!(set(Shell::Posix, Some("x y")).unwrap(), "export A='x y'");
        assert_eq!(
            set(Shell::PowerShell, Some("x'y")).unwrap(),
            "$env:A='x''y'"
        );
        assert_eq!(set(Shell::PowerShell, None).unwrap(), "$env:A=$null");
        assert_eq!(set(Shell::Cmd, Some("x y")).unwrap(), "set \"A=x y\"");
        assert_eq!(set(Shell::Cmd, None).unwrap(), "set \"A=\"");
        let shell = install(nu());
        // 值里的花括号不当占位
        assert_eq!(
            set(shell, Some("{name}{value}")).unwrap(),
            "$env.A = '{name}{value}'"
        );
        assert_eq!(set(shell, None).unwrap(), "hide-env -i A");
        let line = shell.sh_line("echo \"$HOME\"").unwrap();
        assert_eq!(
            shell.run_args(&line),
            ["-l", "-c", "sh -c 'echo \"$HOME\"'"]
        );
        assert_eq!(Shell::Posix.sh_line("echo 1").unwrap(), "echo 1");
        // 没写的没有
        let shell = install(Def {
            bins: words(&["nu"]),
            ..Def::default()
        });
        assert_eq!(set(shell, Some("x")), None);
        assert_eq!(shell.run_args("x"), ["-c", "x"]);
    }

    #[test]
    fn 写错的说得出是哪样() {
        assert_eq!(nu().check(), Ok(()));
        let wrong = |change: fn(&mut Def)| {
            let mut def = nu();
            change(&mut def);
            def.check().unwrap_err()
        };
        for (change, said) in [
            ((|def| def.bins.clear()) as fn(&mut Def), "bins"),
            (|def| def.bins = words(&["/usr/bin/nu"]), "bins"),
            (|def| def.run = words(&["-c"]), "{line}"),
            (|def| def.set = "$env.{name}".into(), "{value}"),
            (|def| def.var = "$env.X".into(), "{name}"),
            (|def| def.call = "a\nb {word}".into(), "一行"),
            (|def| def.prompt = "(".into(), "prompt"),
            (|def| def.prompt = "> x".into(), "dir"),
        ] {
            assert!(wrong(change).contains(said), "{}", wrong(change));
        }
    }

    #[test]
    fn 列出找得到的_插件的顶掉同名的() {
        install(nu());
        let find = |name: &str| match name {
            "nu" | "sh" | "cmd" | "powershell" => Some(PathBuf::from(name)),
            _ => None,
        };
        let shells = installed("", find, Some(Path::new("/opt/xonsh")));
        let ids: Vec<&str> = shells.iter().map(|shell| shell.id.as_str()).collect();
        let nu = shells.iter().find(|shell| shell.id == "nu").unwrap();
        assert_eq!((nu.label.as_str(), &nu.args), ("Nushell", &words(&["-l"])));
        match cfg!(windows) {
            true => assert!(ids.ends_with(&["powershell", "cmd", "nu"]), "{ids:?}"),
            false => assert_eq!(ids, ["login", "nu", "sh"]),
        }
    }
}
