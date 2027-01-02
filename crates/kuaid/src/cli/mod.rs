//! 命令行：`kuai <对象> <动作> [目标] [选项]`（规范见 `docs/design/kuaid/设计.md`「命令行」）。
//!
//! 经本机常驻进程的接口办事，和桌面端用同一套接口；没在跑就拉起来（看状态、日志、停止的不拉）。
//! 带 `--host` 的经它办在名单里的那台主机上（见 [`client`]）。
//! 帮助、报错跟着系统语言，`KUAI_LANG` 可改。`--json` 是给脚本用的稳定输出，表格不保证格式。

// 替代 `println!`、`print!`、`eprintln!`、`eprint!`：读的是 PowerShell 时按它的代码页写
// （见 `out::Text`）。写不出去（读的一方先关了）不管。
macro_rules! outln {
    () => {
        outln!("")
    };
    ($($arg:tt)*) => {
        $crate::cli::out::line($crate::cli::out::stdout(), format_args!($($arg)*))
    };
}

macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!($crate::cli::out::stdout(), $($arg)*);
    }};
}

macro_rules! errln {
    () => {
        errln!("")
    };
    ($($arg:tt)*) => {
        $crate::cli::out::line($crate::cli::out::stderr(), format_args!($($arg)*))
    };
}

macro_rules! err {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!($crate::cli::out::stderr(), $($arg)*);
    }};
}

mod args;
pub(crate) mod client;
mod daemon;
mod data;
mod files;
mod forge;
mod form;
mod library;
mod mcp;
mod memory;
mod notify;
mod oneshot;
pub mod out;
mod page;
mod path;
mod pick;
mod plugin;
mod probe;
mod roll;
mod session;
mod sftp;
mod skill;
mod source;
mod ssh;
mod sync;
mod system;
mod task;
pub(crate) mod tty;
mod view;
mod worktree;

use std::any::TypeId;
use std::ffi::OsString;
use std::path::PathBuf;

use clap::builder::{PathBufValueParser, StringValueParser, TypedValueParser as _};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, ArgAction, Command, CommandFactory as _, FromArgMatches as _};
use fr_core::i18n::{Lang, tr, trc};
use fr_core::program::Hooks;
use fr_core::tf;

use args::{Cli, Cmd};
pub use out::Ctx;

/// 运行命令行，返回退出码。
pub fn run(args: Vec<OsString>) -> i32 {
    set_lang();
    fr_core::offers::Client::Cli.set();
    let matches = match parse(args) {
        Ok(matches) => matches,
        Err(err) => return clap_error(&err),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => return clap_error(&err),
    };
    let ctx = Ctx {
        json: cli.json,
        quiet: cli.quiet,
        yes: cli.yes,
    };
    client::set_target(cli.at_host.map(unpadded));
    // `--current` 说的是这台电脑上的会话：带了 `--host` 的不等连上那台主机再报
    let done = match client::target().is_some() && flagged(&matches, "current") {
        true => Err(out::usage(tf!(
            "无法同时使用 {arg} 和 {other}",
            arg = "--current",
            other = "--host"
        ))),
        false => dispatch(cli.command, &ctx),
    };
    match done {
        Ok(()) => 0,
        Err(err) => {
            // 已经说过的（`status` 的「常驻进程未运行」）不再说
            let text = format!("{err:#}");
            if !text.is_empty() {
                errln!("kuai: {text}");
            }
            out::exit_code(&err)
        }
    }
}

/// 垫在以 `-` 开头的一段话前面的字（零宽，写在报错里也看不见）。
const PAD: char = '\u{200b}';

/// clap 把以 `-` 开头的词都当成选项，一段话（Markdown 的列表、`--resume '-c {id}'`）不是（见 [`is_prose`]）：前面
/// 垫上 [`PAD`]，认完去掉。写错的选项（`--entre`）照旧报未知，不会当成话发出去。`--` 以后的 clap 本来就不当选项。
fn parse(mut args: Vec<OsString>) -> Result<clap::ArgMatches, clap::Error> {
    let cmd = command();
    let end = (args.iter().position(|arg| arg == "--")).unwrap_or(args.len());
    // 哪条命令：它的短选项后面能紧跟着值（`-o报告.md`）
    let leaf = args[..end]
        .iter()
        .fold(&cmd, |at, word| at.find_subcommand(word).unwrap_or(at));
    let shorts: Vec<char> = (leaf.get_arguments())
        .filter(|arg| arg.get_action().takes_values())
        .filter_map(Arg::get_short)
        .collect();
    let mut padded = false;
    for arg in &mut args[..end] {
        if let Some(text) = arg.to_str().filter(|text| is_prose(text, &shorts)) {
            *arg = format!("{PAD}{text}").into();
            padded = true;
        }
    }
    let cmd = match padded {
        true => cmd.mut_subcommands(unpad),
        false => cmd,
    };
    cmd.try_get_matches_from(args)
}

/// 以 `-` 开头的是一段话，不是选项：`=` 以前有选项名里不会有的字（空白、中文、标点）。
fn is_prose(text: &str, shorts: &[char]) -> bool {
    let name = text.split('=').next().unwrap_or_default();
    let mut rest = name.chars().skip(1);
    let attached = rest.next().is_some_and(|short| shorts.contains(&short))
        && rest.next().is_some_and(|next| !next.is_whitespace());
    let of_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    text.starts_with('-') && !attached && !name.chars().all(of_name)
}

/// 去掉垫的字。
fn unpadded(text: String) -> String {
    match text.strip_prefix(PAD) {
        Some(own) if own.starts_with('-') => own.to_string(),
        _ => text,
    }
}

/// 收文字、路径的参数把垫的字去掉。
fn unpad(cmd: Command) -> Command {
    let path = |path: PathBuf| match path.into_os_string().into_string() {
        Ok(text) => PathBuf::from(unpadded(text)),
        Err(path) => PathBuf::from(path),
    };
    cmd.mut_args(|arg| {
        let taken = arg.get_value_parser().type_id();
        match arg.get_action().takes_values() {
            true if taken == TypeId::of::<String>() => {
                arg.value_parser(StringValueParser::new().map(unpadded))
            }
            true if taken == TypeId::of::<PathBuf>() => {
                arg.value_parser(PathBufValueParser::new().map(path))
            }
            _ => arg,
        }
    })
    .mut_subcommands(unpad)
}

/// `kuai hook <程序>`：AI 程序的钩子运行它（见 `crate::hooks`），报给常驻进程。总是成功：失败的 Claude Code 在界面上
/// 报错。它把钩子的输出加进对话，所以只打印项目的说明、插件给的资料（`crate::context`）。不在 Kuai 的会话里、常驻进程没在跑的不报。
pub fn hook(args: &[&str]) -> i32 {
    let Some(&program) = args.first() else {
        return 0;
    };
    let hooks = crate::hooks::hooks_of(program);
    // 串在后面的用户自己的 notify（见 `hooks::user_notify`）照常运行
    if hooks == Some(Hooks::Codex)
        && let Some(mut theirs) = crate::hooks::user_notify(args)
    {
        let _ = theirs.spawn();
    }
    let term = std::env::var("KUAI_TERM").unwrap_or_default();
    if term.is_empty() {
        return 0;
    }
    let payload: serde_json::Value = match hooks {
        // Claude Code 从标准输入给
        Some(Hooks::Claude) => {
            use std::io::Read as _;
            let mut text = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut text);
            serde_json::from_str(&text).unwrap_or_default()
        }
        // Codex 的 notify 给在最后一个参数
        _ => (args.last())
            .and_then(|arg| serde_json::from_str(arg).ok())
            .unwrap_or_default(),
    };
    let event = crate::hooks::event_of(program, &payload);
    if event.is_none() && !crate::context::asks(&payload) {
        return 0;
    }
    if let Ok(Some(mut client)) = client::Client::running() {
        if let Some(event) = event {
            let hook = fr_core::protocol::TermHook {
                term: term.clone(),
                program: program.to_string(),
                event,
            };
            let _ = client.call(
                fr_core::protocol::method::TERM_HOOK,
                serde_json::json!(hook),
            );
        }
        if hooks == Some(Hooks::Claude)
            && let Some(text) = crate::context::hooked(&mut client, program, &term, &payload)
        {
            outln!("{text}");
        }
    }
    0
}

/// 这条命令或它选中的子命令带没带开关 `id`。
fn flagged(matches: &clap::ArgMatches, id: &str) -> bool {
    matches
        .try_get_one::<bool>(id)
        .is_ok_and(|on| on == Some(&true))
        || (matches.subcommand()).is_some_and(|(_, sub)| flagged(sub, id))
}

/// 语言：`KUAI_LANG`，没设跟系统。
pub fn set_lang() {
    let lang = std::env::var("KUAI_LANG")
        .ok()
        .and_then(|code| Lang::parse(&code))
        .unwrap_or_else(|| fr_core::i18n::Language::System.resolve());
    fr_core::i18n::set_lang(lang);
}

fn dispatch(which: Cmd, ctx: &Ctx) -> anyhow::Result<()> {
    match which {
        Cmd::Status => daemon::status(ctx),
        Cmd::Daemon(cmd) => daemon::daemon(ctx, cmd),
        Cmd::Autostart(cmd) => daemon::autostart(ctx, cmd),
        Cmd::Proxy(cmd) => data::proxy(ctx, cmd),
        Cmd::Web(cmd) => data::web(ctx, cmd),
        Cmd::Awake(cmd) => data::awake(ctx, cmd),
        Cmd::Tray(cmd) => data::tray(ctx, cmd),
        Cmd::Sleep(cmd) => data::sleep(ctx, cmd),
        Cmd::Worktree(cmd) => worktree::run(ctx, cmd),
        Cmd::Paths => daemon::paths(ctx),
        Cmd::Log(args) => daemon::log(ctx, args),
        Cmd::Quota(args) => daemon::quota(ctx, args),
        Cmd::System(args) => system::system(ctx, args),
        Cmd::Programs(args) => daemon::programs(ctx, args),
        Cmd::Models(args) => session::models(ctx, args),
        Cmd::Oneshot(cmd) => oneshot::oneshot(ctx, cmd),
        Cmd::Api(args) => daemon::api(ctx, args),
        Cmd::Version => daemon::version(ctx),
        Cmd::Help { command } => help(&command),
        Cmd::Completion { shell } => {
            let mut cmd = command();
            clap_complete::generate(shell, &mut cmd, "kuai", &mut out::stdout());
            Ok(())
        }
        Cmd::Man { out } => man(out),
        Cmd::Session(cmd) => session::session(ctx, cmd),
        Cmd::Archive(cmd) => session::archive(ctx, cmd),
        Cmd::Repo(cmd) => data::repo(ctx, cmd),
        Cmd::Project(cmd) => data::project(ctx, cmd),
        Cmd::Preset(cmd) => data::preset(ctx, cmd),
        Cmd::Host(cmd) => data::host(ctx, cmd),
        Cmd::Ssh(cmd) => ssh::ssh(ctx, cmd),
        Cmd::Task(cmd) => task::task(ctx, cmd),
        Cmd::Fs(cmd) => files::fs(ctx, cmd),
        Cmd::Drop(cmd) => files::drop_files(ctx, cmd),
        Cmd::Skill(cmd) => skill::skill(ctx, cmd),
        Cmd::Source(cmd) => source::source(ctx, cmd),
        Cmd::Memory(args) => memory::memory(ctx, args),
        Cmd::Plugin(cmd) => plugin::plugin(ctx, cmd),
        Cmd::Notify(cmd) => notify::notify(ctx, cmd),
        Cmd::Mcp(cmd) => mcp::mcp(ctx, cmd),
        Cmd::Forge(cmd) => forge::forge(ctx, cmd),
        Cmd::Sync(cmd) => sync::run(ctx, cmd),
    }
}

/// 完整的命令定义：标题、帮助按钮这些换成当前语言的。
pub fn command() -> Command {
    localize(Cli::command())
}

fn localize(cmd: Command) -> Command {
    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{}{{usage}}\n\n{{all-args}}{{after-help}}",
        tr("用法：")
    );
    // 自己也能运行的（`quota`、`quota reset`）不要求给子命令
    let only_groups = cmd.has_subcommands() && !cmd.is_args_conflicts_with_subcommands_set();
    // 放进自己的标题下以后参数按名字排：按定义的先后排回来
    let mut order = 0;
    let cmd = cmd
        .help_template(template)
        .subcommand_help_heading(trc("帮助标题", "命令"))
        .subcommand_value_name(trc("参数名", "命令"))
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .arg(
            Arg::new("help")
                .short('h')
                .long("help")
                // -h、--help 一样：长格式每项占两行、空行隔开，可选值的说明在补全和 man 页里有
                .action(ArgAction::HelpShort)
                .help(tr("显示帮助")),
        )
        // 参数在前、选项在后（各自一组，标题换成当前语言的）
        .mut_args(|arg| {
            order += 1;
            // 值名已经是 yes|no，不再列可选值
            let yes_no = (arg.get_value_names()).is_some_and(|names| names == ["yes|no"]);
            let arg = arg.hide_possible_values(yes_no);
            match arg.is_positional() {
                true => arg.help_heading(tr("参数")).display_order(order),
                false => arg.help_heading(tr("选项")),
            }
        });
    let cmd = match only_groups {
        true => cmd.subcommand_required(true).arg_required_else_help(true),
        false => cmd,
    };
    cmd.mut_subcommands(localize)
}

/// 帮助的文字：clap 写死的英文（`[OPTIONS]`、标题后的冒号、默认值、可选值）换成当前语言的。
fn help_text(text: &str) -> String {
    let mut text = text.replace("[OPTIONS]", tr("[选项]"));
    if fr_core::i18n::lang().is_chinese() {
        for heading in ["参数", "选项", "命令"] {
            text = text.replace(&format!("\n{heading}:\n"), &format!("\n{heading}：\n"));
        }
        text = text
            .replace("[default: ", "[默认：")
            .replace("[possible values: ", "[可选：");
    }
    text
}

/// `kuai help [<命令>…]`。
fn help(path: &[String]) -> anyhow::Result<()> {
    let mut cmd = command();
    cmd.build();
    let mut current = &mut cmd;
    for name in path {
        let next = current.find_subcommand_mut(name);
        let Some(next) = next else {
            return Err(out::usage(tf!("未知命令：{name}", name = name)));
        };
        current = next;
    }
    out!("{}", help_text(&current.render_help().to_string()));
    Ok(())
}

/// `kuaid man`：每个命令一页（发布时生成）。不给目录就把总的那页写到标准输出。
fn man(out: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let cmd = command();
    let Some(dir) = out else {
        clap_mangen::Man::new(cmd).render(&mut out::stdout())?;
        return Ok(());
    };
    std::fs::create_dir_all(&dir)?;
    fn walk(cmd: &Command, name: &str, dir: &std::path::Path) -> anyhow::Result<()> {
        let page = cmd.clone().name(name.to_string());
        let mut file = std::fs::File::create(dir.join(format!("{name}.1")))?;
        clap_mangen::Man::new(page).render(&mut file)?;
        for sub in cmd.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            walk(sub, &format!("{name}-{}", sub.get_name()), dir)?;
        }
        Ok(())
    }
    walk(&cmd, "kuai", &dir)
}

/// clap 解析不了的：帮助照常输出；报错按当前语言写，退出码 2。
fn clap_error(err: &clap::Error) -> i32 {
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            out!("{}", help_text(&err.render().to_string()));
            return 0;
        }
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand | ErrorKind::MissingSubcommand => {
            err!("{}", help_text(&err.render().to_string()));
            return out::USAGE;
        }
        _ => {}
    }
    if fr_core::i18n::lang() == Lang::En {
        err!("{}", err.render().to_string().replace(PAD, ""));
        return out::USAGE;
    }
    let text = |kind: ContextKind| -> String {
        let text = match err.get(kind) {
            Some(ContextValue::String(value)) => value.clone(),
            Some(ContextValue::Strings(values)) => values.join(tr("、")),
            Some(ContextValue::StyledStr(value)) => value.to_string(),
            Some(ContextValue::StyledStrs(values)) => (values.iter())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(tr("、")),
            Some(ContextValue::Number(value)) => value.to_string(),
            _ => String::new(),
        };
        text.replace(PAD, "")
    };
    let (arg, value) = (
        text(ContextKind::InvalidArg),
        text(ContextKind::InvalidValue),
    );
    let mut message = match err.kind() {
        ErrorKind::InvalidSubcommand => tf!(
            "未知命令：{name}",
            name = text(ContextKind::InvalidSubcommand)
        ),
        ErrorKind::UnknownArgument if arg.starts_with('-') => tf!("未知选项：{arg}", arg = arg),
        ErrorKind::UnknownArgument => tf!("多余的参数：{arg}", arg = arg),
        ErrorKind::InvalidValue if value.is_empty() => tf!("{arg} 缺少值", arg = arg),
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            tf!("{arg} 的值无效：{value}", arg = arg, value = value)
        }
        ErrorKind::MissingRequiredArgument => tf!("缺少参数：{arg}", arg = arg),
        ErrorKind::ArgumentConflict => tf!(
            "无法同时使用 {arg} 和 {other}",
            arg = arg,
            other = text(ContextKind::PriorArg)
        ),
        ErrorKind::InvalidUtf8 => tr("参数须为有效的 UTF-8").to_string(),
        ErrorKind::NoEquals
        | ErrorKind::TooFewValues
        | ErrorKind::TooManyValues
        | ErrorKind::WrongNumberOfValues => tf!("{arg} 的值数量不正确", arg = arg),
        _ => {
            err!("{}", err.render());
            return out::USAGE;
        }
    };
    let valid = text(ContextKind::ValidValue);
    if !valid.is_empty() {
        message.push_str(&tf!("。可选：{values}", values = valid));
    }
    let suggested = [ContextKind::SuggestedSubcommand, ContextKind::SuggestedArg]
        .into_iter()
        .map(text)
        .find(|text| !text.is_empty());
    if let Some(suggested) = suggested {
        message.push_str(&tf!("。是指 {name} 吗？", name = suggested));
    }
    errln!("kuai: {message}");
    let usage = text(ContextKind::Usage);
    if let Some(usage) = usage.strip_prefix("Usage: ") {
        errln!("{}{}", tr("用法："), help_text(usage));
    }
    errln!("{}", tr("请使用 --help 查看帮助。"));
    out::USAGE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令定义自洽() {
        command().debug_assert();
    }

    /// 最里面那条命令收到的。
    fn given(line: &[&str]) -> Result<clap::ArgMatches, clap::Error> {
        let args = std::iter::once(&"kuai").chain(line).map(OsString::from);
        let mut at = parse(args.collect())?;
        while let Some((_, inner)) = at.remove_subcommand() {
            at = inner;
        }
        Ok(at)
    }

    #[test]
    fn 以减号开头的一段话是文字_写错的选项照旧报未知() {
        let list = "- 做 A\n- 做 B";
        let text = |line: &[&str], id: &str| -> Result<Vec<String>, String> {
            let found = given(line).map_err(|err| err.to_string())?;
            Ok((found.get_many(id).into_iter().flatten().cloned()).collect())
        };
        for (line, id) in [
            (&["session", "send", "t1", list, "--enter"][..], "text"),
            (&["session", "send", "--enter", "t1", list], "text"),
            (
                &["session", "new", "--chat", "claude", list, "--name", "x"],
                "text",
            ),
            (&["session", "new", "--name", list, "--json"], "name"),
            (&["session", "search", list, "-n", "5"], "query"),
            (
                &["task", "set", "1", "--prompt", list, "--effort", "low"],
                "prompt",
            ),
            (&["plugin", "search", list], "query"),
        ] {
            assert_eq!(
                text(line, id).as_deref(),
                Ok(&[list.to_string()][..]),
                "{line:?}"
            );
        }
        for own in ["-c x", "-中文", "--- 分隔", "-1 度", "--a b=c", "- "] {
            let line = ["preset", "set", "x", "--command", own];
            assert_eq!(
                text(&line, "command").as_deref(),
                Ok(&[own.to_string()][..])
            );
        }
        // 一次收几个的、`--` 后面的照旧
        let line = ["plugin", "search", "- a", "- b", "--refresh"];
        assert_eq!(text(&line, "query").unwrap(), ["- a", "- b"]);
        let line = ["session", "send", "t1", "--enter", "--", "-中文"];
        assert_eq!(text(&line, "text").unwrap(), ["-中文"]);
        // 短选项后面紧跟着的是它的值；路径也一样
        for (own, want) in [
            (&["-o报告 1.md"][..], "报告 1.md"),
            (&["-o=a b.md"], "a b.md"),
            (&["--output", "- 会话 1.md"], "- 会话 1.md"),
        ] {
            let line = [&["session", "export", "t1"], own].concat();
            let found = given(&line).unwrap();
            let output: Option<&PathBuf> = found.get_one("output");
            assert_eq!(output.unwrap(), std::path::Path::new(want));
        }
        // 写错的选项不会当成话；一段话多出来了的，报的是它自己
        for (line, wrong) in [
            (&["session", "send", "t1", "--entre"][..], "--entre"),
            (&["session", "send", "t1", list, "--entre"], "--entre"),
            (&["session", "new", "--name", list, "--wiat"], "--wiat"),
            (&["session", "new", "--name", "--wiat", list], "--wiat"),
            (&["session", "show", "t1", "- x"], "- x"),
        ] {
            let err = given(line).unwrap_err();
            let arg = err.get(ContextKind::InvalidArg).unwrap().to_string();
            assert!(arg.replace(PAD, "").starts_with(wrong), "{line:?} {arg}");
        }
    }

    /// 一行 shell 拆成几条命令、各个词：引号里的是一个词，`#` 起是注释，`<…>` 是要人填的一个词，`[…]` 是可以
    /// 不写的，`$(…)` 取里面那条。文档里几条写在一起的（`task list | show <任务>`、`task enable|disable`）
    /// 一条条拆开，后面的几条可以没写全（回的第二样）。
    fn commands(line: &str) -> Vec<(Vec<String>, bool)> {
        // 没加引号的 `|`：不会和字里的混
        const OR: char = '\u{1}';
        let mut lines = vec![Vec::new()];
        let mut word = String::new();
        let mut quote = None;
        // 在几层 `[…]` 里；这一对里的第二种写法起略过
        let (mut depth, mut skip) = (0, false);
        for c in line.chars().chain([' ']) {
            match (quote, c) {
                (Some(end), _) if c == end => quote = None,
                (Some(_), _) => word.push(c),
                (None, '\'' | '"') => quote = Some(c),
                (None, '<') => {
                    word.push('x');
                    quote = Some('>');
                }
                (None, '#') if word.is_empty() => break,
                (None, '|') => word.push(OR),
                (None, '(') if word.ends_with('$') => word.clear(),
                (None, ' ' | '[' | ']' | ')') => {
                    match std::mem::take(&mut word) {
                        empty if empty.is_empty() || empty == "…" => {}
                        and if and == "&&" => lines.push(Vec::new()),
                        or if depth > 0 && or.chars().eq([OR]) => skip = true,
                        _ if skip => {}
                        word => lines.last_mut().unwrap().push(word),
                    }
                    depth += i32::from(c == '[') - i32::from(c == ']');
                    skip &= depth > 0;
                }
                (None, _) => word.push(c),
            }
        }
        let mut found = Vec::new();
        for words in lines {
            let mut parts = words.split(|word| word.chars().eq([OR]));
            let first = parts.next().unwrap_or_default();
            // 几条共用的那几个词：第一条认到最里面的那个子命令，去掉它
            let mut at = &command();
            let mut shared = first.len().min(1);
            while let Some(inner) = (first.get(shared))
                .and_then(|word| at.find_subcommand(word.split(OR).next().unwrap()))
            {
                at = inner;
                shared += 1;
            }
            let shared = &first[..shared.saturating_sub(1)];
            for (nth, part) in std::iter::once(first).chain(parts).enumerate() {
                let own = part.first().is_some_and(|word| word == "kuai");
                let words = match nth == 0 || own {
                    true => part.to_vec(),
                    false => [shared, part].concat(),
                };
                let many = (words.iter())
                    .map(|word| word.split(OR).count())
                    .max()
                    .unwrap_or(0);
                for nth_word in 0..many {
                    let pick = |word: &String| {
                        let mut ways: Vec<&str> = word.split(OR).collect();
                        ways.swap_remove(nth_word.min(ways.len() - 1)).to_string()
                    };
                    found.push((words.iter().map(pick).collect(), nth > 0));
                }
            }
        }
        found
    }

    #[test]
    fn 文档里的命令拆得开() {
        let split = |line: &str| -> Vec<String> {
            (commands(line).into_iter())
                .map(|(words, _)| words.join(" "))
                .collect()
        };
        assert_eq!(
            split("kuai task list | show <任务> [--json] && ls  # 都行"),
            ["kuai task list", "kuai task show x任务 --json", "ls"]
        );
        assert_eq!(
            split("kuai task enable|disable '我 的'"),
            ["kuai task enable 我 的", "kuai task disable 我 的"]
        );
        assert_eq!(
            split("id=$(kuai preset default [<预设> | --none])"),
            ["kuai preset default x预设"]
        );
        assert_eq!(split("ls | kuai fs read -"), ["ls", "kuai fs read -"]);
    }

    /// 插件的开发文档、给 AI 的技能里写的命令都认得：代码块里的整条读得进去，`plugin call` 问的那几句也对；
    /// 文字里提到的可以没写全，子命令、选项不能错。
    #[test]
    fn 文档里的命令都认得() {
        use clap::error::{ContextKind, ErrorKind::*};
        let own = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let plugins = own.join("../../plugins");
        let mut files = vec![
            plugins.join("README.md"),
            own.join("skill/SKILL.md"),
            own.join("skill/SKILL.en.md"),
        ];
        files.extend(
            (std::fs::read_dir(plugins.join("docs")).unwrap()).map(|entry| entry.unwrap().path()),
        );
        let (mut found, mut wrong) = (0, Vec::new());
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let mut block: Option<&str> = None;
            for line in text.lines() {
                let whole = match (line.strip_prefix("```"), block) {
                    (Some(info), None) => {
                        block = Some(info);
                        continue;
                    }
                    (Some(_), Some(_)) => {
                        block = None;
                        continue;
                    }
                    (None, Some("sh")) => true,
                    (None, Some(_)) => continue,
                    (None, None) => false,
                };
                let lines: Vec<&str> = match whole {
                    true => vec![line],
                    false => line.split('`').skip(1).step_by(2).collect(),
                };
                for (words, more) in lines.into_iter().flat_map(commands) {
                    if words.first().is_none_or(|first| first != "kuai") {
                        continue;
                    }
                    found += 1;
                    let err = match command().try_get_matches_from(&words) {
                        Err(err) => err,
                        Ok(matches) => {
                            let cli = Cli::from_arg_matches(&matches).unwrap();
                            if let Cmd::Plugin(args::PluginCmd::Call { calls, .. }) = cli.command
                                && !calls.iter().any(|word| word == "-")
                                && let Err(err) = probe::asks(calls)
                            {
                                wrong.push(format!("{file:?}\n{line}\n{err}"));
                            }
                            continue;
                        }
                    };
                    let short = matches!(
                        err.kind(),
                        MissingRequiredArgument
                            | MissingSubcommand
                            | DisplayHelpOnMissingArgumentOrSubcommand
                    );
                    // 要人填的那个词填不进去（端口、几选一、一串选项）：不算
                    let blank = [ContextKind::InvalidValue, ContextKind::InvalidArg]
                        .iter()
                        .filter_map(|kind| err.get(*kind))
                        .any(|value| value.to_string().starts_with('x'));
                    if !(blank || short && (!whole || more)) {
                        wrong.push(format!("{file:?}\n{line}\n{words:?}\n{err}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(found > 250, "{found}");
    }

    /// 给 AI 的技能中英文两份写的是同样的命令。
    #[test]
    fn 技能的两份命令一样() {
        let blocks = |text: &str| -> Vec<String> {
            let mut inside = false;
            let mut found = Vec::new();
            for line in text.lines().map(str::trim) {
                match line.strip_prefix("```") {
                    Some(info) => inside = info == "sh",
                    None if inside => found.extend(commands(line)),
                    None => {}
                }
            }
            // 要人填的、说给人听的字两份不一样
            let blank = |word: &String| match word.starts_with(['x', '<']) || !word.is_ascii() {
                true => "…".to_string(),
                false => word.clone(),
            };
            (found.into_iter())
                .map(|(words, _)| words.iter().map(blank).collect::<Vec<_>>().join(" "))
                .collect()
        };
        let zh = blocks(include_str!("../../skill/SKILL.md"));
        assert!(zh.len() > 100, "{}", zh.len());
        assert_eq!(zh, blocks(include_str!("../../skill/SKILL.en.md")));
    }

    #[test]
    fn 中文帮助() {
        fr_core::i18n::set_lang(Lang::Zh);
        let mut cmd = command();
        cmd.build();
        let session = cmd.find_subcommand_mut("session").unwrap();
        let capture = session.find_subcommand_mut("capture").unwrap();
        let text = help_text(&capture.render_help().to_string());
        assert!(
            text.contains("用法：kuai session capture [选项] [会话]"),
            "{text}"
        );
        assert!(text.contains("参数：") && text.contains("选项："), "{text}");
        assert!(
            text.contains("--json") && text.contains("显示帮助"),
            "{text}"
        );
        assert!(
            !text.contains("Options") && !text.contains("Usage"),
            "{text}"
        );
        // 可选值带说明的命令，--help 也是短格式
        let err = (command().try_get_matches_from(["kuai", "task", "add", "--help"])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let text = help_text(&err.render().to_string());
        assert!(
            text.contains("[可选：") && !text.contains("Possible"),
            "{text}"
        );
    }

    #[test]
    fn 用法错的退出码是_2() {
        fr_core::i18n::set_lang(Lang::Zh);
        let parse = |args: &[&str]| {
            let args = std::iter::once("kuai").chain(args.iter().copied());
            command().try_get_matches_from(args)
        };
        let err = parse(&["sesion", "list"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidSubcommand);
        assert_eq!(clap_error(&err), out::USAGE);
        let err = parse(&["session", "capture", "t1", "--area", "nope"]).unwrap_err();
        assert_eq!(clap_error(&err), out::USAGE);
        // 不带目标、也没有 --current
        assert!(parse(&["session", "capture"]).is_err());
        assert!(parse(&["session", "capture", "--current"]).is_ok());
        assert!(parse(&["session", "list", "--json", "-q"]).is_ok());
    }

    #[test]
    fn 新建会话的参数() {
        let parse = |args: &[&str]| {
            let args = std::iter::once("kuai").chain(args.iter().copied());
            command().try_get_matches_from(args)
        };
        assert!(parse(&["session", "new", "--", "npm", "run", "dev"]).is_ok());
        assert!(
            parse(&[
                "session", "new", "--chat", "claude", "你好", "--model", "opus"
            ])
            .is_ok()
        );
        // 模型、思考深度只给对话；对话不跟预设、命令
        assert!(parse(&["session", "new", "--model", "opus"]).is_err());
        assert!(parse(&["session", "new", "--chat", "claude", "--preset", "构建"]).is_err());
        assert!(parse(&["session", "new", "--chat", "claude", "--", "ls"]).is_err());
    }

    #[test]
    fn 全局的_host_选项() {
        let parse = |args: &[&str]| {
            let args = std::iter::once("kuai").chain(args.iter().copied());
            let matches = command().try_get_matches_from(args)?;
            Cli::from_arg_matches(&matches).map(|cli| (cli, matches))
        };
        // 写在哪一级都行
        for args in [
            &["--host", "dev", "session", "list"][..],
            &["session", "--host=dev", "list"],
            &["session", "list", "--host", "dev"],
        ] {
            let (cli, _) = parse(args).unwrap();
            assert_eq!(cli.at_host.as_deref(), Some("dev"), "{args:?}");
        }
        assert!(parse(&["status"]).unwrap().0.at_host.is_none());
        // 空的主机名不当成本机
        assert!(parse(&["--host", "", "status"]).is_err());
        // 和子命令里叫「主机」的参数不相干
        let (cli, _) = parse(&["host", "show", "web", "--host", "dev"]).unwrap();
        assert_eq!(cli.at_host.as_deref(), Some("dev"));
        assert!(matches!(&cli.command, Cmd::Host(args::HostCmd::Show { host }) if host == "web"));
        // `--current` 在哪个命令上都认得出
        let current = |args: &[&str]| flagged(&parse(args).unwrap().1, "current");
        assert!(current(&[
            "session",
            "send",
            "--current",
            "x",
            "--host",
            "dev"
        ]));
        assert!(current(&["--host", "dev", "session", "close", "--current"]));
        assert!(!current(&["--host", "dev", "session", "show", "t1"]));
        assert!(!current(&["--host", "dev", "status"]));
    }

    #[test]
    fn 主机名单的命令() {
        let parse = |args: &[&str]| {
            let args = std::iter::once("kuai").chain(args.iter().copied());
            command().try_get_matches_from(args)
        };
        // 添加：名称和目标都要，从文件读的除外
        assert!(
            parse(&[
                "host",
                "add",
                "web",
                "root@web",
                "--jump",
                "跳板",
                "--identity-file",
                "~/.ssh/id_web",
                "--forward-agent",
                "yes",
                "--start-dir",
                "/srv",
                "--auto-connect",
                "no",
                "--enabled",
                "no",
            ])
            .is_ok()
        );
        assert!(parse(&["host", "add", "web"]).is_err());
        assert!(parse(&["host", "add", "--from", "host.json"]).is_ok());
        assert!(parse(&["host", "add", "web", "root@web", "--auto-connect", "maybe"]).is_err());
        assert!(
            parse(&[
                "host",
                "set",
                "web",
                "--name",
                "网站",
                "--destination",
                "root@web2",
                "--jump",
                "-",
                "--password-auth",
                "yes",
            ])
            .is_ok()
        );
        assert!(parse(&["host", "set"]).is_err());
        assert!(parse(&["host", "delete", "web", "db", "--yes"]).is_ok());
        assert!(parse(&["host", "delete"]).is_err());
        assert!(parse(&["host", "test", "web"]).is_ok());
        assert!(parse(&["host", "test"]).is_err());
        assert!(parse(&["host", "forward", "web", "3000"]).is_ok());
        assert!(parse(&["host", "forward", "web", "3000", "--listen", "8080"]).is_ok());
        assert!(parse(&["host", "forward", "web"]).is_err());
        assert!(parse(&["host", "forward", "web", "0"]).is_err());
        assert!(parse(&["host", "forward", "web", "70000"]).is_err());
        assert!(parse(&["host", "forward", "web", "3000", "--listen", "0"]).is_err());
        assert!(parse(&["host", "secret", "set", "web", "--stdin"]).is_ok());
        assert!(parse(&["host", "secret", "delete", "web", "db"]).is_ok());
        assert!(parse(&["host", "secret", "delete"]).is_err());
        assert!(parse(&["host", "invite", "--address", "example.com:2222"]).is_ok());
        assert!(parse(&["host", "join"]).is_err());
        assert!(parse(&["host", "join", "ABCD-EFGH-JKLM", "--from", "dev@web"]).is_ok());
        assert!(parse(&["host", "allow", "web", "--code", "1234"]).is_ok());
        assert!(parse(&["host", "deny"]).is_err());
        assert!(parse(&["host", "ask", "--cancel"]).is_ok());
        assert!(parse(&["host", "leave", "--yes"]).is_ok());
        assert!(parse(&["host", "succeed", "-", "--from", "web"]).is_ok());
        assert!(parse(&["host", "succeed", "web"]).is_err());
        assert!(parse(&["host", "renew"]).is_ok());
    }
}
