//! 改主机上的预设用的纯计算（电脑版设置页、网页「管理此主机」共用）：排序、复制为新预设、从别的主机
//! 复制、现成的例子，表单里的配置目录、同一个登录、命令前的配置目录变量、自动图标。

use crate::i18n::tr;
use crate::preset::{Place, Preset, new_id};
use crate::program::Program;
use crate::programs::{Home, Login};

/// 现成的例子（设置里「添加示例」）：把右键点的对象交给终端里的 AI。
pub fn examples() -> Vec<Preset> {
    let example = |name: &str, command: &str, place: Place| Preset {
        id: String::new(),
        name: name.to_string(),
        command: command.to_string(),
        resume: String::new(),
        icon: Program::CLAUDE.spec().logo.unwrap_or_default().to_string(),
        hue: None,
        shown: false,
        places: vec![place],
        background: false,
        program: String::new(),
        home: String::new(),
        runner: None,
    };
    vec![
        example(
            tr("让 Claude Code 评审此提交"),
            "claude \"评审提交 $sha，指出有风险的改动\"",
            Place::Commit,
        ),
        example(
            tr("让 Claude Code 讲解此文件"),
            "claude \"讲解 $file 的结构和关键逻辑\"",
            Place::File,
        ),
    ]
}

/// 第 `from` 个放到第 `index` 个前面以后在第几个：往下拖时先拿了出来，后面的都往前挪了一位。原来
/// 照 `index` 插，往下拖的落到了指示线下面那一行的后面。
pub fn drop_index(from: usize, index: usize) -> usize {
    match from < index {
        true => index - 1,
        false => index,
    }
}

/// `list` 里和 `preset` 是同一个预设的那一个：id 一样的，没有再找名称一样的（内置的不能换，不算）。
pub fn matching(list: &[Preset], preset: &Preset) -> Option<usize> {
    list.iter()
        .position(|have| have.id == preset.id)
        .or_else(|| (list.iter()).position(|have| have.name == preset.name && !have.builtin()))
}

/// 从别的主机复制一个预设进来：这边有同一个（[`matching`]）就换成那边的（id 也用那边的），没有就加在
/// 最后。返回被换掉的那个原来的 id 和现在的 id（「默认运行」指着它时跟着改）。
pub fn copy_into(list: &mut Vec<Preset>, mut preset: Preset) -> Option<(String, String)> {
    match matching(list, &preset) {
        Some(at) => {
            let renamed = (list[at].id.clone(), preset.id.clone());
            list[at] = preset;
            Some(renamed)
        }
        None => {
            if list.iter().any(|have| have.id == preset.id) {
                preset.id = new_id(list);
            }
            list.push(preset);
            None
        }
    }
}

/// 自己加的预设可以挑的线条图标。
pub const GLYPHS: [&str; 12] = [
    "play", "terminal", "sparkles", "code", "rocket", "globe", "wrench", "package", "server",
    "database", "bot", "zap",
];

/// 别的主机上的一个预设和这台的比。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compared {
    /// 这台有同一个，内容也一样
    Same,
    /// 这台有同一个，内容不一样：复制过来是替换
    Replace,
    New,
}

pub fn compare(mine: &[Preset], theirs: &Preset) -> Compared {
    match matching(mine, theirs) {
        None => Compared::New,
        Some(at) => {
            let same = Preset {
                id: theirs.id.clone(),
                ..mine[at].clone()
            } == *theirs;
            match same {
                true => Compared::Same,
                false => Compared::Replace,
            }
        }
    }
}

/// 「复制为新预设」：照主机 `host` 上的 `preset` 起一个新的（还没有 id）。继续上次的对话和照程序表得出的一样就留空，
/// 以后改了命令它跟着变。
pub fn duplicate(preset: &Preset, host: &str) -> Preset {
    let mut copy = Preset {
        id: String::new(),
        shown: true,
        ..preset.clone()
    };
    let derived = Preset {
        resume: String::new(),
        ..copy.clone()
    }
    .resume_command(host);
    if derived.as_deref() == Some(copy.resume.as_str()) {
        copy.resume.clear();
    }
    copy
}

/// 配置目录现在的情况（输入框下面那一行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeState {
    /// 写法不对：不是绝对路径，也不以 `~` 开头
    Bad,
    /// 还在问主机
    Checking,
    /// 目录还不存在
    Missing,
    LoggedIn {
        account: String,
        plan: String,
    },
    LoggedOut,
    /// 问不出来（主机没连着、太旧、程序没装）：不写
    Unknown,
}

/// 目录的写法比是不是同一个：分隔符不分正反，末尾的不算。
pub fn dir_key(dir: &str) -> String {
    dir.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

/// `homes`（主机上这家程序的配置目录）里 `typed` 填的那一个；空着是默认的。
pub fn home_of<'a>(homes: &'a [Home], typed: &str) -> Option<&'a Home> {
    match typed.trim().is_empty() {
        true => homes.iter().find(|home| home.default),
        false => (homes.iter()).find(|home| dir_key(&home.dir) == dir_key(typed)),
    }
}

/// 填的配置目录 `typed` 现在的情况；`homes` 是主机上读到的（None 是还没读到），`asking`：正在问主机。
pub fn home_state(homes: Option<&[Home]>, typed: &str, asking: bool) -> HomeState {
    if !crate::preset::home_ok(typed) {
        return HomeState::Bad;
    }
    match homes.and_then(|homes| home_of(homes, typed)) {
        None if asking => HomeState::Checking,
        None => HomeState::Unknown,
        Some(home) if !home.exists => HomeState::Missing,
        Some(home) => match home.login {
            Login::Yes => HomeState::LoggedIn {
                account: home.account.clone(),
                plan: home.plan.clone(),
            },
            Login::No => HomeState::LoggedOut,
            Login::Unknown => HomeState::Unknown,
        },
    }
}

/// 别的预设里和这个是同一个登录的（同一家程序、同一个配置目录）头一个的名称。`homes` 用来认默认目录
/// 写出来的样子（留空和写了默认目录是同一个）。
pub fn same_login(
    others: &[Preset],
    skip: &str,
    program: Program,
    typed: &str,
    homes: &[Home],
) -> Option<String> {
    let default = (homes.iter().find(|home| home.default)).map(|home| dir_key(&home.dir));
    let key = |home: &str| match home.trim().is_empty() {
        true => default.clone().unwrap_or_default(),
        false => dir_key(home),
    };
    let mine = key(typed);
    (others.iter())
        .filter(|preset| preset.id != skip && (preset.shown || !preset.places.is_empty()))
        .find(|preset| preset.program() == Some(program) && key(&preset.home) == mine)
        .map(|preset| preset.name.clone())
}

/// 命令前面写的这家程序的配置目录变量：返回去掉它的命令和它的值。没写是 None。
pub fn lift_home(command: &str) -> Option<(String, &'static str, String)> {
    let var = Program::of_command(command)?.config_env?;
    let (_, home) =
        (crate::task::command_env(command).into_iter().rev()).find(|(name, _)| name == var)?;
    Some((crate::task::without_env(command, &[var]), var, home))
}

/// 没挑过图标时用的：程序的图标，哪家都不是用三角。
pub fn icon_for(program: Option<Program>) -> String {
    (program.and_then(|program| program.spec().logo))
        .unwrap_or("play")
        .to_string()
}

#[cfg(test)]
mod tests {
    // 不用 `super::*`：那样会把界面库的 `test` 宏也带进来，盖掉标准的 `#[test]`
    use super::{Home, HomeState, Login, Program, home_state, lift_home, same_login};

    fn home(dir: &str, default: bool, exists: bool, login: Login, account: &str) -> Home {
        Home {
            dir: dir.into(),
            default,
            exists,
            login,
            account: account.into(),
            plan: "Max 5x".into(),
            presets: Vec::new(),
        }
    }

    #[test]
    fn 配置目录的情况_留空是默认的_写法不分正反斜杠() {
        let homes = [
            home("~/.claude", true, true, Login::Yes, "main@example.com"),
            home("~/.claude-work", false, true, Login::No, ""),
            home("~/.claude-new", false, false, Login::Unknown, ""),
        ];
        let state = |typed: &str| home_state(Some(&homes), typed, true);
        assert!(
            matches!(state(""), HomeState::LoggedIn { account, .. } if account == "main@example.com")
        );
        assert!(matches!(state(" ~/.claude/ "), HomeState::LoggedIn { .. }));
        assert_eq!(state(r"~\.claude-work"), HomeState::LoggedOut);
        assert_eq!(state("~/.claude-new"), HomeState::Missing);
        assert_eq!(state("rel/dir"), HomeState::Bad);
        // 不在读到的里面：能问的在问，不能问的不写
        assert_eq!(state("~/.claude-other"), HomeState::Checking);
        assert_eq!(
            home_state(Some(&homes), "~/.claude-other", false),
            HomeState::Unknown
        );
        assert_eq!(home_state(None, "", true), HomeState::Checking);
        assert_eq!(home_state(None, "", false), HomeState::Unknown);
    }

    #[test]
    fn 同一家程序同一个目录是同一个登录() {
        let homes = [home("~/.claude", true, true, Login::Yes, "")];
        let mut main = crate::preset::builtin_of("claude").unwrap();
        let mut second = main.clone();
        (second.id, second.name) = ("custom-1".into(), "Claude Work".into());
        second.home = "~/.claude-work".into();
        let others = [main.clone(), second];
        let same =
            |skip: &str, typed: &str| same_login(&others, skip, Program::CLAUDE, typed, &homes);
        assert_eq!(same("custom-9", "").as_deref(), Some("Claude Code"));
        assert_eq!(
            same("custom-9", "~/.claude/").as_deref(),
            Some("Claude Code")
        );
        assert_eq!(
            same("custom-9", r"~\.claude-work").as_deref(),
            Some("Claude Work")
        );
        assert_eq!(same("custom-1", "~/.claude-work"), None, "自己不算");
        assert_eq!(same("custom-9", "~/.claude-x"), None);
        assert_eq!(same_login(&others, "", Program::CODEX, "", &homes), None);
        // 关着的预设不算
        main.shown = false;
        assert_eq!(same_login(&[main], "x", Program::CLAUDE, "", &homes), None);
    }

    #[test]
    fn 命令前面的配置目录变量移进配置目录() {
        assert_eq!(
            lift_home("CLAUDE_CONFIG_DIR=~/.claude-work claude --verbose"),
            Some((
                "claude --verbose".into(),
                "CLAUDE_CONFIG_DIR",
                "~/.claude-work".into()
            ))
        );
        assert_eq!(
            lift_home(r#"env A=1 CODEX_HOME="~/my codex" codex"#),
            Some(("env A=1 codex".into(), "CODEX_HOME", "~/my codex".into()))
        );
        // 别的变量、别家的变量、认不出的程序不动
        assert_eq!(lift_home("FOO=1 claude"), None);
        assert_eq!(lift_home("CODEX_HOME=~/x claude"), None);
        assert_eq!(lift_home("CLAUDE_CONFIG_DIR=~/x npm run dev"), None);
        assert_eq!(lift_home("claude"), None);
    }
}
