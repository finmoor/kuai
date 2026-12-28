//! 会话在列表里叫什么：kuaid 算好放进 [`TermInfo::label`]，桌面端、命令行都照它写。
//!
//! 起过名字的用起的；定时任务开的叫任务的名字（同一个任务开着几次的，后面写开始时间）；SSH 会话叫它
//! 连的那台主机；别的按程序设的标题、开它的预设，同一个仓库里重名的，序号最小的那个不加，别的后面加上「#」和自己的序号（和仓库
//! 终端页侧栏里那一格的序号一样；不直接写数字：「pwsh 7」像版本号）。起了名字的照样占着默认的名字：改一个的名字、结束一个，别的都不变。
//! 不绑仓库的会话（[`is_session_dir`]）各在各的目录里，后面写建它的时间。都没有时是空的，客户端按
//! 自己的语言写「终端 N」（[`fallback`]）：列表推给所有客户端，不能带哪一种语言的字。

use crate::i18n::tr;
use crate::preset::{Preset, program_of};
use crate::program::Program;
use crate::protocol::{Archived, SessionStart, TermInfo, is_session_dir};
use crate::schedule::Wall;
use crate::task::TERM_KEY_SEPARATOR;
use crate::tf;

/// 会话的名字（`key`）拆成仓库路径和序号：第 1 个就是路径，之后的是路径、分隔符和序号。
pub fn split_key(key: &str) -> (&str, u32) {
    match key.rsplit_once(TERM_KEY_SEPARATOR) {
        Some((path, number)) => match number.parse() {
            Ok(number) if number >= 2 => (path, number),
            _ => (key, 1),
        },
        None => (key, 1),
    }
}

/// 定时任务开的会话：哪个任务的哪次运行。
#[derive(Debug, Clone, Copy)]
pub struct TaskOf<'a> {
    /// 任务的编号
    pub task: &'a str,
    pub name: &'a str,
    /// 运行的编号
    pub run: &'a str,
    /// 本该运行的时间（主机的本地时间）
    pub at: &'a Wall,
    /// 实际开始的时间（1970 年以来的秒数）
    pub started: u64,
}

/// 算名字用的一个会话。
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    pub info: &'a TermInfo,
    pub task: Option<TaskOf<'a>>,
    /// SSH 会话连的那台主机叫什么（主机已经移除了的没有）
    pub host: Option<&'a str>,
}

/// 各个会话列表里写的名字，和 `items` 一一对应；空的是交给客户端写（[`fallback`]）。`presets`：
/// 这台主机的预设（手敲启动的 AI 程序按它起名，没有的再按内置的）；`now`：主机现在的本地时间，
/// 同一个任务开着几次时写开始时间用，不知道时只写时分。
pub fn labels(items: &[Item], presets: &[Preset], now: Option<&Wall>) -> Vec<String> {
    // 先算各个会话默认叫什么，再看同一个仓库里有没有重名的
    let places: Vec<(&str, u32)> = items.iter().map(|item| split_key(&item.info.key)).collect();
    let bases: Vec<Option<String>> = items
        .iter()
        .zip(&places)
        .map(|(item, (path, _))| base(item, path, presets))
        .collect();
    let same_path = |a: &str, b: &str| a.replace('\\', "/") == b.replace('\\', "/");
    items
        .iter()
        .enumerate()
        .map(|(ix, item)| {
            if !item.info.name.is_empty() {
                return item.info.name.clone();
            }
            if let Some(task) = &item.task {
                return task_label(task, items, now);
            }
            let (path, number) = places[ix];
            let base = bases[ix].as_deref();
            if is_session_dir(path) {
                let when = session_dir_when(path);
                return match base.filter(|base| !base.contains(['/', '\\', '~'])) {
                    Some(base) if number >= 2 => format!("{base} {when} ({number})"),
                    Some(base) => format!("{base} {when}"),
                    None => String::new(),
                };
            }
            let Some(base) = base else {
                return String::new();
            };
            let first = (0..items.len())
                .filter(|&other| {
                    same_path(places[other].0, path) && bases[other].as_deref() == Some(base)
                })
                .map(|other| places[other].1)
                .min();
            match first == Some(number) {
                true => base.to_string(),
                false => format!("{base} #{number}"),
            }
        })
        .collect()
}

/// 没起名字时默认叫什么。
fn base(item: &Item, path: &str, presets: &[Preset]) -> Option<String> {
    let info = item.info;
    if let Some(task) = &item.task {
        return Some(task.name.to_string());
    }
    if let Some(host) = item.host {
        return Some(host.to_string());
    }
    let title = info.title.as_deref().filter(|title| !title.is_empty());
    // Codex 写在标题末尾的「 | 目录名」和仓库同名时去掉
    let folder = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path);
    let title = title.map(|title| without_folder(title, folder));
    // 不是从预设开的：里面跑着认得出的 AI 程序时叫它的预设名，不叫 shell 的名字（它不设标题的话）
    let program = match &info.start {
        Some(_) => None,
        None => (info.programs.as_deref())
            .filter(|programs| {
                crate::program::Program::of_names(programs.iter().map(String::as_str)).is_some()
            })
            .and_then(|programs| start_named(programs, presets)),
    };
    display_name(title, info.start.as_ref().or(program.as_ref()))
}

/// 定时任务开的：叫任务的名字；同一个任务开着几次的，后面写开始时间（比序号好认），同一分钟里
/// 开了几次的（手动连着点）再带上秒。
fn task_label(task: &TaskOf, items: &[Item], now: Option<&Wall>) -> String {
    let siblings: Vec<&TaskOf> = items
        .iter()
        .filter_map(|item| item.task.as_ref())
        .filter(|other| other.task == task.task)
        .collect();
    if siblings.len() < 2 {
        return task.name.to_string();
    }
    let mut when = crate::task_text::short_when(task.at, now);
    if siblings
        .iter()
        .any(|other| other.run != task.run && other.at == task.at)
    {
        when.push_str(&format!(":{:02}", task.started % 60));
    }
    format!("{} {when}", task.name)
}

/// 客户端写的名字：kuaid 算好的，没有就按客户端的语言写「终端 N」（不绑仓库的写「终端」和建它的时间）。
pub fn shown(info: &TermInfo) -> String {
    match info.label.is_empty() {
        true => fallback(&info.key),
        false => info.label.clone(),
    }
}

/// 没有名字的会话叫什么：「终端 N」；不绑仓库的写「终端」和建它的时间。
pub fn fallback(key: &str) -> String {
    let (path, number) = split_key(key);
    if is_session_dir(path) {
        let when = session_dir_when(path);
        return match number {
            0 | 1 => format!("{} {when}", tr("终端")),
            n => format!("{} {when} ({n})", tr("终端")),
        };
    }
    tf!("终端 {n}", n = number.to_string())
}

/// 不绑仓库的会话的目录（`~/.kuai/sessions/20261124-1530`，同一分钟里的第二个是 `…-2`）写成
/// 「11-24 15:30」「11-24 15:30 #2」；不是这种写法的原样写目录名。
pub fn session_dir_when(path: &str) -> String {
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path);
    let mut parts = name.splitn(3, '-');
    let (day, time, more) = (parts.next(), parts.next(), parts.next());
    let digits = |text: &str, n: usize| text.len() == n && text.bytes().all(|b| b.is_ascii_digit());
    match (day, time) {
        (Some(day), Some(time)) if digits(day, 8) && digits(time, 4) => {
            let base = format!(
                "{}-{} {}:{}",
                &day[4..6],
                &day[6..8],
                &time[..2],
                &time[2..]
            );
            match more {
                Some(n) => format!("{base} #{n}"),
                None => base,
            }
        }
        _ => name.to_string(),
    }
}

/// 终端叫什么：从预设开的，标题还是 shell 自己的（见 [`shell_title`]）或者没有标题时叫预设的名字；
/// 程序自己设了标题（Claude Code 会写在做的事）就用标题，去掉前面的状态符（见 [`without_status`]）。
/// 都没有是 None。`start` 也可以是按在跑的程序认出来的预设（[`program_start`]）。
pub fn display_name(title: Option<&str>, start: Option<&SessionStart>) -> Option<String> {
    let title = title.map(without_status).filter(|title| !title.is_empty());
    match (title, start) {
        (Some(title), Some(start)) if shell_title(title) => Some(start.name.clone()),
        // shell 提示符设的「用户@主机: 目录」：同一个仓库的终端用户、主机都一样，只留目录。不然名字很长，
        // 同一个目录开两个时区分用的序号常被截掉
        (Some(title), None) => match prompt_dir(title) {
            Some("") => None,
            Some(dir) => Some(dir.to_string()),
            None => Some(short_title(title)),
        },
        (Some(title), _) => Some(short_title(title)),
        (None, Some(start)) => Some(start.name.clone()),
        (None, None) => None,
    }
}

/// AI 助手写在标题前面、表示在干活还是闲着的符号（程序表的 [`crate::program::Term::title_marks`]、
/// [`crate::program::Term::title_range`]）。行上、标签上已经有形状认程序、颜色表示状态的图标，名字里
/// 再带它就重复了，而且状态一变名字跟着变。
fn status_mark(c: char) -> bool {
    crate::program::Program::all().any(|program| {
        program.term.title_marks.contains(&c)
            || (program.term.title_range).is_some_and(|(from, to)| (from..=to).contains(&c))
    })
}

/// 写在会话名前面表示是哪个程序的（[`crate::program::Term::title_tag`]，OpenCode 的「OC | 会话名」）。
/// 和图标重复，去掉。
fn program_tags() -> impl Iterator<Item = &'static str> {
    crate::program::Program::all().filter_map(|program| program.term.title_tag)
}

/// 去掉标题前面的状态符（[`status_mark`]，后面跟着空格的才算）、程序标记（[`program_tags`]）和会话名前后另写着的
/// （[`crate::program::Term::title_frame`]）；都没有的原样，去掉以后没有会话名的是空的。
pub fn without_status(title: &str) -> &str {
    let rest = without_mark(title);
    let alerts = crate::program::Program::all().flat_map(|program| program.term.title_alerts);
    let rest = (alerts
        .into_iter()
        .find_map(|alert| rest.strip_prefix(alert)))
    .unwrap_or(rest);
    // Antigravity CLI 等人确认时写在最前面：`⚑ 1 needs you · `
    let waiting = rest
        .strip_prefix('⚑')
        .and_then(|rest| rest.split_once(" · "));
    let rest = waiting.map_or(rest, |(_, rest)| rest);
    if let Some(name) = program_tags().find_map(|tag| rest.strip_prefix(tag)) {
        return name.trim_start();
    }
    let frames = crate::program::Program::all().filter_map(|program| program.term.title_frame);
    for (lead, folder) in frames {
        let Some(name) = rest.strip_prefix(lead) else {
            continue;
        };
        return match folder {
            "" => name.trim(),
            folder => name.rsplit_once(folder).map_or("", |(name, _)| name.trim()),
        };
    }
    rest
}

/// 去掉标题前面的状态符（[`status_mark`]，后面跟着空格的才算）；没有的原样。
fn without_mark(title: &str) -> &str {
    let title = title.trim_start();
    match title.chars().next() {
        Some(mark) if status_mark(mark) => {
            let after = &title[mark.len_utf8()..];
            let after = after.strip_prefix('\u{FE0F}').unwrap_or(after);
            match after.is_empty() || after.starts_with(char::is_whitespace) {
                true => after.trim_start(),
                false => title,
            }
        }
        _ => title,
    }
}

/// 去掉标题末尾和 `folder` 同名的「 | 目录名」。Codex（0.172）的标题是「会话标题 | 目录名」，终端开在
/// 仓库根上时目录名就是仓库名：会话页按仓库分组、仓库标签页上都写着，再写一遍重复，还把会话标题挤成
/// 省略号。开在子目录里的（目录名和仓库名不同）、不是这种写法的原样。不分大小写：Windows 上 kuaid
/// 报的路径是小写的。前面写着程序标记的（OpenCode 的「OC | 会话名」）不是这种写法：会话名正好和
/// 目录同名时不能当目录名去掉。
pub fn without_folder<'a>(title: &'a str, folder: &str) -> &'a str {
    let title = title.trim_end();
    if program_tags().any(|tag| without_mark(title).starts_with(tag)) {
        return title;
    }
    let folder = folder.trim();
    match title.rsplit_once(" | ") {
        Some((head, tail))
            if !folder.is_empty() && tail.trim().to_lowercase() == folder.to_lowercase() =>
        {
            head.trim_end()
        }
        _ => title,
    }
}

/// 窗口标题 `title` 里没有会话名的（pi 没起名的只写目录名）换成对话的标题 `talk`；有的、不知道对话标题的原样。
pub fn titled<'a>(title: &'a str, talk: &'a str) -> &'a str {
    let named = without_status(title);
    match !talk.is_empty() && (named.is_empty() || shell_title(named)) {
        true => talk,
        false => title,
    }
}

/// 归档的会话叫什么，同在线的会话行：起过的名字；程序设的标题、开它的预设的名字（[`display_name`]，
/// 不是从预设开的照里面那个 AI 程序的预设）；都没有是「终端 N」（[`fallback`]）。
pub fn archived(info: &Archived, presets: &[Preset]) -> String {
    if !info.name.is_empty() {
        return info.name.clone();
    }
    let start = info.start.clone().or_else(|| {
        (!info.program.is_empty())
            .then(|| start_named(std::slice::from_ref(&info.program), presets))
            .flatten()
    });
    let path = split_key(&info.key).0;
    let folder = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path);
    let title = (!info.title.is_empty()).then(|| without_folder(&info.title, folder));
    display_name(title, start.as_ref()).unwrap_or_else(|| fallback(&info.key))
}

/// 主机 `host` 上在跑的程序照哪个预设再开：先按 `presets` 里预设的命令认（第一个词是这个程序），再按那台上
/// 内置的认。认不出是 None。只认 AI 程序：别的命令按第一个词对上预设不一定是那个预设（`npm test` 和
/// 叫「开发服务器」的 `npm run dev`）。
pub fn program_start(host: &str, programs: &[String], presets: &[Preset]) -> Option<SessionStart> {
    start_of(programs, presets, |id| crate::preset::builtin_on(host, id))
}

/// 同 [`program_start`]，只拿它起名、画图标：哪台主机上内置的都认，带来它的插件停用、卸掉了也认得。
pub fn start_named(programs: &[String], presets: &[Preset]) -> Option<SessionStart> {
    start_of(programs, presets, crate::preset::builtin_of)
}

fn start_of(
    programs: &[String],
    presets: &[Preset],
    builtin: impl Fn(&str) -> Option<Preset>,
) -> Option<SessionStart> {
    programs.iter().find_map(|name| {
        let name = program_of(name);
        if name.is_empty() {
            return None;
        }
        (presets.iter())
            .find(|preset| program_of(&preset.run()) == name)
            .cloned()
            .or_else(|| builtin(Program::by_bin(&name)?.id))
            .map(|preset| SessionStart::of(&preset))
    })
}

/// Windows 上 shell 刚启动时标题是它的完整路径（`C:\...\pwsh.exe`）：只留程序名。
pub fn short_title(title: &str) -> String {
    let is_program_path = title.to_lowercase().ends_with(".exe") && title.contains(['\\', '/']);
    match title.rsplit(['\\', '/']).next() {
        // 结尾的 .exe 是 ASCII，按字节截不会截到半个字
        Some(name) if is_program_path => name[..name.len() - 4].to_string(),
        _ => title.to_string(),
    }
}

/// 「用户@主机: 目录」这种标题里的目录；不是这种写法的是 None。
fn prompt_dir(title: &str) -> Option<&str> {
    let (head, rest) = title.trim().split_once(':')?;
    (head.contains('@') && !head.contains(char::is_whitespace)).then(|| rest.trim())
}

/// 这是 shell 自己设的标题：Windows 上刚启动时是它的程序路径（`C:\...\pwsh.exe`）；Linux 上常见的
/// 是「用户@主机: 目录」，或者就是 shell 的名字；Nushell 是当前目录。npm 装的 Codex 这类程序不设标题，标题一直是 shell 的。
pub fn shell_title(title: &str) -> bool {
    let title = title.trim();
    let program_path = title.to_lowercase().ends_with(".exe") && title.contains(['\\', '/']);
    let user_at_host = title
        .split_once(':')
        .is_some_and(|(head, _)| head.contains('@') && !head.contains(char::is_whitespace));
    // Nushell、有的 zsh 主题：闲着是当前目录，运行时是提示符和命令
    let drive = |b: &[u8]| {
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
    };
    let dir = drive(title.as_bytes())
        || title == "~"
        || ["/", "~/", "~\\"]
            .iter()
            .any(|head| title.starts_with(head))
            && !title.contains(char::is_whitespace);
    program_path
        || user_at_host
        || dir
        || crate::shell::dir(title).is_some()
        || crate::shell::known(&program_of(title)) && !title.contains(' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::builtins;
    use crate::task::term_key;

    fn term(id: &str, key: &str, title: &str) -> TermInfo {
        TermInfo {
            term: id.into(),
            key: key.into(),
            title: (!title.is_empty()).then(|| title.to_string()),
            alive: true,
            ..TermInfo::default()
        }
    }

    fn named(items: &[TermInfo]) -> Vec<String> {
        let items: Vec<Item> = (items.iter())
            .map(|info| Item {
                info,
                task: None,
                host: None,
            })
            .collect();
        labels(&items, &builtins(""), None)
    }

    #[test]
    fn ssh_会话叫连的那台主机() {
        let relay = "C:\\Users\\u\\.kuai\\bin\\kuaid.exe";
        let mut list = [
            term("t1", &term_key("ssh/h1", 1), "root@web-01: ~"),
            term("t2", &term_key("ssh/h1", 2), relay),
            term("t3", &term_key("ssh/h2", 1), relay),
            term("t4", &term_key("ssh/h3", 1), "root@old: ~"),
        ];
        list[2].name = "机房".into();
        let hosts = [Some("网站"), Some("网站"), Some("交换机"), None];
        let items: Vec<Item> = (list.iter().zip(hosts))
            .map(|(info, host)| Item {
                info,
                task: None,
                host,
            })
            .collect();
        assert_eq!(
            labels(&items, &builtins(""), None),
            ["网站", "网站 #2", "机房", "~"].map(String::from)
        );
    }

    #[test]
    fn 同一个仓库里重名的_序号最小的不加() {
        let pwsh = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
        let list = [
            term("t1", &term_key("c:/work/app", 1), pwsh),
            term("t2", &term_key("c:/work/app", 2), pwsh),
            term("t3", &term_key("c:/work/app", 3), "构建中"),
            term("t4", &term_key("c:/work/lib", 1), pwsh),
            term("t5", &term_key("c:/work/app", 4), ""),
        ];
        assert_eq!(
            named(&list),
            ["pwsh", "pwsh #2", "构建中", "pwsh", ""].map(String::from)
        );
        // 起了名字的用起的，照样占着默认的名字：别的不变
        let mut list = list;
        list[0].name = "前端".into();
        assert_eq!(
            named(&list)[..2],
            ["前端".to_string(), "pwsh #2".to_string()]
        );
    }

    #[test]
    fn 预设开的和手敲启动的_ai_程序() {
        let pwsh = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
        let mut codex = term("t1", "c:/work/app", pwsh);
        codex.start = Some(SessionStart::command("codex --no-alt-screen"));
        let mut agy = term("t2", &term_key("c:/work/app", 2), pwsh);
        agy.programs = Some(vec!["agy".into()]);
        let mut npm = term("t3", &term_key("c:/work/app", 3), pwsh);
        npm.programs = Some(vec!["npm".into()]);
        assert_eq!(
            named(&[codex, agy, npm]),
            ["codex", "Antigravity CLI", "pwsh"].map(String::from)
        );
    }

    #[test]
    fn 定时任务开的_几次运行写开始时间() {
        let at = |hour: u32| Wall {
            year: 2026,
            month: 12,
            day: 7,
            hour,
            minute: 0,
        };
        let (nine, ten) = (at(9), at(10));
        let list = [
            term("t1", "c:/work/app", ""),
            term("t2", &term_key("c:/work/app", 2), ""),
            term("t3", &term_key("c:/work/app", 3), ""),
            term("t4", &term_key("c:/work/app", 4), ""),
        ];
        // (任务, 运行, 本该运行的时间, 实际开始的秒数)
        let runs = [
            ("task1", "r1", &nine, 100),
            ("task1", "r2", &ten, 200),
            ("task1", "r3", &ten, 245),
            ("task2", "r4", &ten, 300),
        ];
        let items: Vec<Item> = list
            .iter()
            .zip(runs)
            .map(|(info, (task, run, at, started))| Item {
                info,
                task: Some(TaskOf {
                    task,
                    name: "巡检",
                    run,
                    at,
                    started,
                }),
                host: None,
            })
            .collect();
        assert_eq!(
            labels(&items, &[], Some(&nine)),
            ["巡检 09:00", "巡检 10:00:20", "巡检 10:00:05", "巡检"].map(String::from)
        );
    }

    #[test]
    fn 不绑仓库的会话写建它的时间_没名字的交给客户端() {
        let dir = "/home/u/.kuai/sessions/20261124-1530";
        let list = [
            term("t1", dir, "Claude Code"),
            term("t2", &term_key(dir, 2), "~/x"),
        ];
        assert_eq!(
            named(&list),
            ["Claude Code 11-24 15:30", ""].map(String::from)
        );
        assert_eq!(session_dir_when(dir), "11-24 15:30");
        assert_eq!(session_dir_when("/x/20261124-1530-2"), "11-24 15:30 #2");
        assert_eq!(session_dir_when("/x/repo"), "repo");
    }

    #[test]
    fn 标题是程序的完整路径时只留程序名() {
        assert_eq!(
            short_title(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            "pwsh"
        );
        assert_eq!(short_title(r"C:\WINDOWS\system32\cmd.EXE"), "cmd");
        // 不是路径、路径后面还跟着别的：照原样
        assert_eq!(short_title("✳ Claude Code"), "✳ Claude Code");
        assert_eq!(short_title("me@dev: ~/src"), "me@dev: ~/src");
        assert_eq!(
            short_title(r"C:\WINDOWS\system32\cmd.exe - git status"),
            r"C:\WINDOWS\system32\cmd.exe - git status"
        );
    }

    #[test]
    fn 名字的拆法() {
        assert_eq!(split_key("c:/a"), ("c:/a", 1));
        assert_eq!(split_key(&term_key("c:/a", 3)), ("c:/a", 3));
        assert_eq!(split_key("c:/a\u{1f}x"), ("c:/a\u{1f}x", 1));
    }

    #[test]
    fn 写着目录的标题是_shell_的() {
        for title in [
            "C:/work/a b",
            "C:/work/app> codex",
            "~",
            "~/app",
            "/srv/app",
        ] {
            assert!(shell_title(title), "{title}");
        }
        for title in ["/init 加规则", "修 C: 盘", "C: 盘满了", "~ 差不多"] {
            assert!(!shell_title(title), "{title}");
        }
        crate::shell::tests::install(crate::shell::tests::nu());
        assert!(shell_title("~/app> codex --search"));
    }

    #[test]
    fn 从预设开的终端_标题是_shell_的就叫预设的名字() {
        let start = SessionStart::command("codex --no-alt-screen");
        let name = |title: Option<&str>| display_name(title, Some(&start));
        assert_eq!(name(None).as_deref(), Some("codex"));
        assert_eq!(
            name(Some("C:\\Program Files\\PowerShell\\7\\pwsh.exe")).as_deref(),
            Some("codex")
        );
        assert_eq!(name(Some("dev@box: ~/src/kuai")).as_deref(), Some("codex"));
        assert_eq!(name(Some("bash")).as_deref(), Some("codex"));
        // 程序自己设的标题照用，Claude Code 写在前面的状态符去掉：干活时 ◐、◑ 轮换，闲着是 ✳
        assert_eq!(name(Some("✳ 改设置页")).as_deref(), Some("改设置页"));
        assert_eq!(name(Some("\u{25D0} 改设置页")).as_deref(), Some("改设置页"));
        assert_eq!(name(Some("\u{25D1} 改设置页")).as_deref(), Some("改设置页"));
        assert_eq!(
            name(Some("✳\u{FE0F} 改设置页")).as_deref(),
            Some("改设置页")
        );
        // Codex 干活时的转圈（盲文点阵），OpenCode 的「OC | 」
        assert_eq!(
            name(Some("⠼ Count to 15 | repo")).as_deref(),
            Some("Count to 15 | repo")
        );
        assert_eq!(name(Some("OC | 数到 15")).as_deref(), Some("数到 15"));
        assert_eq!(name(Some("OpenCode")).as_deref(), Some("OpenCode"));
        // Antigravity CLI 前面写着自己的名字，等人确认时还有一段；pi 后面还有目录名，没起名的只有目录名
        for (title, want) in [
            ("Antigravity CLI · 数到 15", "数到 15"),
            ("⚑ 1 needs you · Antigravity CLI · 数到 15", "数到 15"),
            ("Antigravity CLI", "Antigravity CLI"),
            ("π - 数到 - 15 - demo", "数到 - 15"),
            ("π - demo", "codex"),
            ("⚑ 记号", "⚑ 记号"),
        ] {
            assert_eq!(name(Some(title)).as_deref(), Some(want), "{title}");
        }
        // 窗口标题里没有会话名的照对话的
        for (title, want) in [
            ("π - demo", "修登录"),
            ("", "修登录"),
            ("C:\\Windows\\system32\\cmd.exe", "修登录"),
            ("π - 起了名 - demo", "π - 起了名 - demo"),
            ("✳ 改设置页", "✳ 改设置页"),
        ] {
            assert_eq!(titled(title, "修登录"), want, "{title}");
        }
        assert_eq!(titled("π - demo", ""), "π - demo");
        // 只有状态符：当作没有标题
        assert_eq!(name(Some("✳ ")).as_deref(), Some("codex"));
        assert_eq!(display_name(Some("\u{25D1}"), None), None);
        // 不在最前面的、后面没跟空格的（标题本身就是盲文）不动
        assert_eq!(name(Some("改 ✳ 设置页")).as_deref(), Some("改 ✳ 设置页"));
        assert_eq!(name(Some("⠼⠼ 点字")).as_deref(), Some("⠼⠼ 点字"));
        assert_eq!(name(Some("OC|x")).as_deref(), Some("OC|x"));
        assert_eq!(
            name(Some("bash 脚本说明")).as_deref(),
            Some("bash 脚本说明")
        );
        assert_eq!(
            display_name(Some("✳ Claude Code"), None).as_deref(),
            Some("Claude Code")
        );
        // 不是从预设开的：照原来的写法
        assert_eq!(
            display_name(Some("C:\\Windows\\pwsh.exe"), None).as_deref(),
            Some("pwsh")
        );
        assert_eq!(display_name(None, None), None);
        // 提示符设的「用户@主机: 目录」只留目录
        assert_eq!(
            display_name(Some("dev@box: ~/src/kuai"), None).as_deref(),
            Some("~/src/kuai")
        );
        assert_eq!(
            display_name(Some("me@devbox:~/proj"), None).as_deref(),
            Some("~/proj")
        );
        assert_eq!(display_name(Some("dev@box:"), None), None);
        // 带空格的不算（「a@b 的会话: x」是程序自己设的）
        assert_eq!(
            display_name(Some("fix bug @ login: done"), None).as_deref(),
            Some("fix bug @ login: done")
        );
    }

    #[test]
    fn 归档的会话_名字的算法同在线的会话行() {
        let claude = Archived {
            key: "/work/app".into(),
            title: "me@host: /work/app".into(),
            program: "claude".into(),
            ..Archived::default()
        };
        // shell 自己的标题：叫里面那个程序的预设名
        assert_eq!(archived(&claude, &[]), "Claude Code");
        // 从预设开的叫预设的名字
        let preset = Archived {
            start: Some(SessionStart {
                name: "副号".into(),
                ..SessionStart::command("claude")
            }),
            ..claude.clone()
        };
        assert_eq!(archived(&preset, &[]), "副号");
        // 程序设了标题的用标题，Codex 末尾的仓库目录名去掉
        let titled = Archived {
            title: "修登录 | app".into(),
            ..preset.clone()
        };
        assert_eq!(archived(&titled, &[]), "修登录");
        // 起过名字的用起的
        let named = Archived {
            name: "后端".into(),
            ..titled
        };
        assert_eq!(archived(&named, &[]), "后端");
        // 什么都没有：「终端 N」
        let bare = Archived {
            key: crate::task::term_key("/work/app", 3),
            ..Archived::default()
        };
        assert_eq!(archived(&bare, &[]), fallback(&bare.key));
    }

    #[test]
    fn codex_标题末尾的仓库目录名去掉() {
        let title = "Count to 15 and finish | repo-codex";
        assert_eq!(
            without_folder(title, "repo-codex"),
            "Count to 15 and finish"
        );
        // Windows 上 kuaid 报的路径是小写的；末尾带空格的
        assert_eq!(without_folder("修 bug | Kuai ", "kuai"), "修 bug");
        assert_eq!(without_folder("a | b | kuai", "kuai"), "a | b");
        // 开在子目录里（目录名不是仓库名）、不是这种写法、没有目录名的，原样
        assert_eq!(without_folder(title, "crates"), title);
        assert_eq!(without_folder("repo-codex", "repo-codex"), "repo-codex");
        assert_eq!(without_folder("x|repo-codex", "repo-codex"), "x|repo-codex");
        assert_eq!(without_folder(title, ""), title);
        // OpenCode 的会话名正好和仓库同名：不是 Codex 的写法，原样，去掉程序标记后照会话名
        assert_eq!(without_folder("OC | kuai", "kuai"), "OC | kuai");
        assert_eq!(
            display_name(Some(without_folder("OC | kuai", "kuai")), None).as_deref(),
            Some("kuai")
        );
        // 等人处理时，前面写着的一段一闪一闪
        for title in [
            "[ . ] Action Required | 修 bug | kuai",
            "[ ! ] Action Required | 修 bug | kuai",
        ] {
            let title = without_folder(title, "kuai");
            assert_eq!(display_name(Some(title), None).as_deref(), Some("修 bug"));
        }
        // 和去状态符一起：干活时的标题
        let start = SessionStart::command("codex");
        let working = without_folder("⠼ Count to 15 and finish | repo-codex", "repo-codex");
        assert_eq!(
            display_name(Some(working), Some(&start)).as_deref(),
            Some("Count to 15 and finish")
        );
    }

    #[test]
    fn 手敲启动的_ai_程序按预设起名() {
        let presets = builtins("");
        let start = |programs: &[&str]| {
            let programs: Vec<String> = programs.iter().map(|p| p.to_string()).collect();
            start_named(&programs, &presets).map(|start| start.name)
        };
        assert_eq!(start(&["agy"]).as_deref(), Some("Antigravity CLI"));
        assert_eq!(start(&["codex.exe"]).as_deref(), Some("Codex"));
        assert_eq!(start(&["pwsh"]), None);
        assert_eq!(start(&[]), None);
        // agy 不设标题，标题一直是 shell 的：叫预设的名字；程序设了标题的照用标题
        let agy = start_named(&["agy".to_string()], &presets);
        let shell = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
        assert_eq!(
            display_name(Some(shell), agy.as_ref()).as_deref(),
            Some("Antigravity CLI")
        );
        assert_eq!(
            display_name(Some("Count to 15"), agy.as_ref()).as_deref(),
            Some("Count to 15")
        );
        // 改过名字的预设、删掉了内置的：先按自己的列表，没有再按内置的
        let mut mine = builtins("");
        mine.retain(|preset| preset.id != "agy");
        mine[0].name = "Claude".to_string();
        let named =
            |program: &str| start_named(&[program.to_string()], &mine).map(|start| start.name);
        assert_eq!(named("claude").as_deref(), Some("Claude"));
        assert_eq!(named("agy").as_deref(), Some("Antigravity CLI"));
    }
}
