//! 预设的程序和配置目录（能力 `preset_program`，见 [`fr_core::preset::Preset::home`]）：
//!
//! - `preset.homes`：一家程序在这台主机上有哪些配置目录、各自登录的账号。默认目录之外，列主目录下名字
//!   以默认目录的名字开头、里面有这家程序的配置的（`~/.claude-work`、`~/.codex-team`）。
//! - `preset.inspect`：预设的命令是包装脚本、别名（`claude-work`）时，读出它运行的是程序表里的哪家、设了
//!   哪个配置目录，界面上问要不要填进去。只认写法简单的，认不出就不提示。
//! - 登录状态、账号（[`account`]）：像在终端里那样带着配置目录运行各家查登录的命令。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::preset::Preset;
use fr_core::program::{Program, Status as Check};
use fr_core::programs::{Home, Homes, HomesAsk, Inspected, Login, plan_label};
use fr_core::protocol::SessionStart;
use fr_core::task;
use serde::{Deserialize, Serialize};

use crate::sync::LockExt as _;

/// 问到的存多久
const KEPT: Duration = Duration::from_secs(60);
/// 一条命令最多等多久
const WAIT: Duration = Duration::from_secs(20);
/// 脚本最多读多少字节
const SCRIPT_MAX: u64 = 64 << 10;

/// 一个登录：登录了没有、账号（邮箱）、订阅。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Account {
    pub login: Login,
    pub account: String,
    pub plan: String,
}

type Kept = HashMap<(&'static str, String), (Instant, Account)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT_ACCOUNTS: std::sync::OnceLock<Mutex<Kept>> = std::sync::OnceLock::new();
    KEPT_ACCOUNTS.get_or_init(Mutex::default)
}

/// 这家程序没设配置目录变量时的目录：常驻进程自己的环境里设了的用它，不然是主目录下的
/// [`fr_core::program::Spec::config_dir`]。这家没有这个变量是 None。
pub(crate) fn default_dir(program: Program) -> Option<PathBuf> {
    let (var, name) = program.config_env.zip(program.config_dir)?;
    Some(match std::env::var_os(var).filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()).join(name),
    })
}

/// 比目录是不是同一个用的：去掉末尾的分隔符，Windows 上不分大小写、分隔符不分正反。
fn key(dir: &Path) -> String {
    let text = dir.to_string_lossy();
    let text = text.trim_end_matches(['/', '\\']);
    match cfg!(windows) {
        true => text.replace('/', "\\").to_lowercase(),
        false => text.to_string(),
    }
}

/// 目录写给人看、填进预设的样子：主目录下的写成 `~/…`，别的原样。
pub(crate) fn shown(dir: &Path) -> String {
    let home = PathBuf::from(fr_core::dir::home());
    match dir.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.to_string_lossy().replace('\\', "/")),
        Err(_) => dir.to_string_lossy().into_owned(),
    }
}

/// 配置目录统一成一种写法（[`fr_core::quota::Account::homes`]）：主目录下的是 `~/…`，程序默认的是空串。
/// 展开不了的原样。
pub(crate) fn plain(program: Program, home: &str) -> String {
    if home.is_empty() {
        return String::new();
    }
    let Some(dir) = resolve(home) else {
        return home.to_string();
    };
    match default_dir(program).is_some_and(|default| key(&default) == key(&dir)) {
        true => String::new(),
        false => shown(&dir).trim_end_matches(['/', '\\']).to_string(),
    }
}

/// 预设里填的配置目录展开成路径；展开不了（引用了别的变量）、不是绝对路径的是 None。
pub(crate) fn resolve(home: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(crate::launch_env::expand_home(home.trim())?);
    dir.is_absolute().then_some(dir)
}

/// 命令 `command` 起的这家程序用哪个配置目录：命令里设的，没设是默认的。这家没有这个变量、展开不了的是
/// None。
pub(crate) fn dir_of(program: Program, command: &str) -> Option<PathBuf> {
    let var = program.config_env?;
    // `--settings` 里的比命令前面的优先
    let set = (crate::launch_env::lift(command).into_iter())
        .chain(fr_core::task::command_settings_env(command, None))
        .filter(|(name, value)| name == var && !value.trim().is_empty())
        .last();
    match set {
        Some((_, home)) => resolve(&home),
        None => default_dir(program),
    }
}

/// 在跑的程序（进程 `pid`、参数 `argv`）用着的配置目录。读不到它的环境、这家没有这个变量的是 None。
pub(crate) fn dir_in_use(program: Program, pid: u32, argv: &[String]) -> Option<PathBuf> {
    let home = Used::of(program, pid, argv)?.home(program);
    match home.is_empty() {
        true => default_dir(program),
        false => resolve(&home),
    }
}

/// 会话里的程序是用哪个账号、要不要确认跑着的。同一家程序几个账号各用一个配置目录：休眠恢复、归档「继续」照它
/// （[`start_of`]），不然会接到默认的那个账号上。开会话的预设说不准：普通终端里手动运行的没有预设，从预设开的
/// 也可能退出来换一个账号。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Used {
    /// 用着哪几个目录（程序表的 [`Program::config_vars`]）：变量名 → 目录，没设的、就是默认的是空串
    dirs: BTreeMap<String, String>,
    /// 参数里没有「全部跳过」确认的那个（[`skip_all`]），恢复时也不带。读不到参数的算有
    #[serde(default)]
    asks: bool,
}

impl Used {
    /// 进程 `pid`（参数是 `argv`）的。读不到它的环境（进程没了、macOS）是 None。
    pub(crate) fn of(program: Program, pid: u32, argv: &[String]) -> Option<Used> {
        let settings = match program.settings {
            true => task::settings_env(argv, crate::term::process_cwd(pid).as_deref()),
            false => Vec::new(),
        };
        let dirs = (program.config_vars()).map(|var| {
            let value = match last(&settings, var) {
                Some(set) => set.to_string(),
                None => crate::term::process_var(pid, var)?.unwrap_or_default(),
            };
            Some((var.to_string(), tidy(program, var, &value)))
        });
        Some(Used {
            dirs: dirs.collect::<Option<_>>()?,
            asks: !argv.is_empty() && skip_all(program, argv).is_none(),
        })
    }

    /// 配置目录，见 [`plain`]。
    pub(crate) fn home(&self, program: Program) -> String {
        (program.config_env)
            .and_then(|var| self.dirs.get(var).cloned())
            .unwrap_or_default()
    }

    /// 命令 `command` 换成这样跑：目录写得不一样的换掉，要确认的去掉「全部跳过」的参数，别的原样。换不了的是
    /// None：`--settings` 里写着别的目录（它比前面的变量优先）；写着别的目录的包装脚本（多半是照脚本里设的填的，
    /// 换了前面的不管用）。
    fn set_in(&self, program: Program, command: &str) -> Option<String> {
        let settings = match program.settings {
            true => task::command_settings_env(command, None),
            false => Vec::new(),
        };
        let wraps = Program::of_command(&task::shown_command(command)) != Some(program);
        let mut command = command.to_string();
        for (var, used) in &self.dirs {
            let same = |set: &str| tidy(program, var, set) == *used;
            if let Some(set) = last(&settings, var) {
                match same(set) {
                    true => continue,
                    false => return None,
                }
            }
            let env = task::command_env(&command);
            let written = last(&env, var).unwrap_or_default();
            // 不是绝对路径的，写进命令也说不准是哪儿
            if same(written) || (!used.is_empty() && resolve(used).is_none()) {
                continue;
            }
            if wraps && !written.is_empty() {
                return None;
            }
            command = task::without_env(&command, &[var]);
            if !used.is_empty() {
                command = format!("{} {command}", task::env_word(var, used));
            }
        }
        if self.asks {
            let words = task::word_spans(&command);
            let texts: Vec<String> = words.iter().map(|(_, _, word)| word.clone()).collect();
            if let Some(skip) = skip_all(program, &texts) {
                let drop: Vec<bool> = (0..words.len()).map(|at| skip.contains(&at)).collect();
                command = task::drop_words(&command, &words, &drop);
            }
        }
        Some(command)
    }

    /// 都是默认的目录。
    fn plain(&self) -> bool {
        self.dirs.values().all(String::is_empty)
    }
}

/// 参数 `words` 里这家程序「全部跳过」确认的（[`fr_core::program::Args::confirm`]）是第几个到第几个。
fn skip_all(program: Program, words: &[String]) -> Option<std::ops::Range<usize>> {
    let skip: Vec<&str> = program.args()?.confirm[3]?.split_whitespace().collect();
    let at = (words.windows(skip.len())).position(|some| some == skip.as_slice())?;
    Some(at..at + skip.len())
}

/// `env` 里变量 `var` 的值，后写的算。
fn last<'a>(env: &'a [(String, String)], var: &str) -> Option<&'a str> {
    (env.iter().rev())
        .find(|(name, _)| name == var)
        .map(|(_, value)| value.as_str())
}

/// 目录统一成一种写法：配置目录见 [`plain`]，别的（[`fr_core::program::Spec::config_also`]）没有默认的。
fn tidy(program: Program, var: &str, value: &str) -> String {
    match program.config_env == Some(var) {
        true => plain(program, value),
        false => resolve(value).map_or_else(
            || value.to_string(),
            |dir| shown(&dir).trim_end_matches(['/', '\\']).to_string(),
        ),
    }
}

/// 接着会话里的程序 `program`（`claude` 这样）时照哪条命令开，再换成它跑着的样子（`used`，见 [`Used::set_in`]）：
///
/// - 开会话的 `own`，运行的是这个程序的。在运行环境里的原样：里面的目录和外面的对不上。
/// - 手动运行的：用着默认目录的照这个程序内置的预设；用着别的目录的照用同一个目录的预设（同一个账号，可能是
///   包装脚本，还设了别的），没有的同默认的。都不放进运行环境。
/// - 不知道跑着的样子（`used` 是 None）照这个程序的预设，`presets` 里的优先。
pub(crate) fn start_of(
    own: Option<SessionStart>,
    program: &str,
    used: Option<&Used>,
    presets: &[Preset],
) -> Option<SessionStart> {
    let runs = |command: &str| fr_core::preset::program_of(command) == program;
    let own = own.filter(|start| runs(&start.command));
    if own.as_ref().is_some_and(|start| start.runner.is_some()) {
        return own;
    }
    let outside = |preset: &Preset| SessionStart {
        runner: None,
        ..SessionStart::of(preset)
    };
    let any = || fr_core::session_name::program_start("", &[program.to_string()], presets);
    let (Some(known), Some(used)) = (Program::by_bin(program), used) else {
        return own.or_else(any);
    };
    let with = |start: SessionStart| {
        let command = used.set_in(known, &start.command)?;
        Some(SessionStart { command, ..start })
    };
    // 别的预设里写着「全部跳过」的不拿来用：手动运行的不一定要这样
    let same = |preset: &&Preset| {
        let run = preset.run();
        let words: Vec<String> = (task::word_spans(&run).into_iter())
            .map(|(_, _, word)| word)
            .collect();
        runs(&run)
            && skip_all(known, &words).is_none()
            && used.set_in(known, &run).as_ref() == Some(&run)
    };
    own.and_then(with)
        .or_else(|| {
            (presets.iter().filter(|_| !used.plain()))
                .find(same)
                .map(outside)
        })
        .or_else(|| {
            let builtins = fr_core::preset::builtins("");
            let builtin = builtins.iter().find(|preset| runs(&preset.run()));
            with(outside(builtin?))
        })
        .or_else(|| with(SessionStart::command(program)))
        .or_else(any)
}

/// 主目录 `home` 下，名字和默认的配置目录 `name`（`.claude`、`.pi/agent`）相近、里面有这家程序的配置
/// （[`fr_core::program::Spec::config_files`]）的目录：`~/.claude-work`、`~/.pi-work`、`~/.pi/agent-work`。
fn nearby(program: Program, home: &Path, name: &str) -> Vec<PathBuf> {
    let first = name.split('/').next().unwrap_or(name);
    let mut places = vec![(home.to_path_buf(), first)];
    if let Some((parent, last)) = name.rsplit_once('/') {
        places.push((home.join(parent), last));
    }
    let mut found: Vec<PathBuf> = (places.iter())
        .flat_map(|(place, start)| {
            let entries = std::fs::read_dir(place).into_iter().flatten().flatten();
            entries.filter(move |entry| {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                file.len() > start.len() && file.starts_with(start)
            })
        })
        .map(|entry| entry.path())
        .filter(|dir| (program.config_files.iter()).any(|file| dir.join(file).is_file()))
        .collect();
    found.sort();
    found
}

/// `preset.homes`。
pub fn homes(ask: &HomesAsk) -> Homes {
    let program = ask.program;
    let (Some(default), Some(name)) = (default_dir(program), program.config_dir) else {
        return Homes::default();
    };
    let mut dirs = vec![default.clone()];
    dirs.extend(nearby(program, &PathBuf::from(fr_core::dir::home()), name));
    if let Some(asked) = resolve(&ask.home)
        && !dirs.iter().any(|dir| key(dir) == key(&asked))
    {
        dirs.push(asked);
    }
    dirs.dedup_by_key(|dir| key(dir));
    // 几个目录一起问
    let asked: Vec<_> = dirs
        .into_iter()
        .map(|dir| {
            let is_default = key(&dir) == key(&default);
            let refresh = ask.refresh;
            std::thread::spawn(move || {
                let exists = dir.is_dir();
                let account = match exists {
                    true => account(program, (!is_default).then_some(dir.as_path()), refresh),
                    false => Account::default(),
                };
                Home {
                    dir: shown(&dir),
                    default: is_default,
                    exists,
                    login: account.login,
                    account: account.account,
                    plan: account.plan,
                    presets: Vec::new(),
                }
            })
        })
        .collect();
    Homes {
        items: (asked.into_iter())
            .filter_map(|thread| thread.join().ok())
            .collect(),
    }
}

/// 这家程序在配置目录 `dir`（None 是默认的）里登录了没有、是哪个账号。问到的存 [`KEPT`]，`refresh` 时
/// 不用存着的。
pub(crate) fn account(program: Program, dir: Option<&Path>, refresh: bool) -> Account {
    let at = (program.id, dir.map(key).unwrap_or_default());
    if !refresh
        && let Some((when, found)) = kept().locked().get(&at)
        && when.elapsed() < KEPT
    {
        return found.clone();
    }
    let found = ask_account(program, dir);
    kept().locked().insert(at, (Instant::now(), found.clone()));
    found
}

/// 问登录了没有（程序表的 [`Check`]）：Claude Code `auth status`（带账号、订阅）、Codex `login status`
/// （账号、订阅读它存的登录凭据里的声明）、OpenCode `auth list`、Antigravity CLI 问一次额度（没有单独
/// 的命令）、pi 列一次模型（登录过、配了密钥的那几家才有）。
fn ask_account(program: Program, dir: Option<&Path>) -> Account {
    let Some(check) = program.setup.status else {
        return Account::default();
    };
    let args = match check {
        Check::Claude => "auth status --json",
        Check::Codex => "login status",
        // 不经常驻的服务（没开着的话会替用户拉起一个），用自己的
        Check::OpenCode => "auth list --standalone",
        Check::Agy => "usage --json",
        Check::Pi => "--list-models",
    };
    // 配置目录写在命令前面：和预设运行时一样（`crate::launch_env`）
    let command = match (dir, program.config_env) {
        (Some(dir), Some(var)) => format!(
            "{} {}",
            fr_core::task::env_word(var, &dir.to_string_lossy()),
            program.bin()
        ),
        _ => program.bin().to_string(),
    };
    // 它自己的服务一起来就加载 MCP，问完一起结束。登录不在配置目录里，给它一个空的
    let command = match check {
        Check::OpenCode => {
            let empty = crate::programs::own_dir(program);
            let _ = std::fs::create_dir_all(&empty);
            let var = fr_core::task::env_word("XDG_CONFIG_HOME", &empty.to_string_lossy());
            format!("{var} {command}")
        }
        _ => command,
    };
    let Ok(out) = crate::programs::ask(program, &command, args, WAIT) else {
        return Account::default();
    };
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.stderr.trim().is_empty() {
        text.push('\n');
        text.push_str(&out.stderr);
    }
    match check {
        Check::Claude => claude_account(&text),
        Check::Codex => {
            let mut found = Account {
                login: codex_login(&text),
                ..Account::default()
            };
            if found.login == Login::Yes {
                let home = (dir.map(Path::to_path_buf)).or_else(|| default_dir(program));
                let auth =
                    home.and_then(|home| std::fs::read_to_string(home.join("auth.json")).ok());
                if let Some((account, plan)) = auth.as_deref().and_then(codex_claims) {
                    (found.account, found.plan) = (account, plan);
                }
            }
            found
        }
        Check::OpenCode if out.code == Some(0) => Account {
            login: opencode_login(&text),
            ..Account::default()
        },
        Check::OpenCode => Account::default(),
        Check::Agy => Account {
            login: agy_login(out.code, &text),
            ..Account::default()
        },
        Check::Pi => pi_account(&text),
    }
}

/// `claude auth status --json`：`loggedIn`、`email`、`planTier`（没有时用 `subscriptionType`）。
fn claude_account(text: &str) -> Account {
    let start = text.find('{').unwrap_or(0);
    let json: Option<serde_json::Value> = serde_json::from_str(text[start..].trim()).ok();
    let Some(json) = json else {
        return Account::default();
    };
    let word = |name: &str| json[name].as_str().unwrap_or_default().to_string();
    let login = match json["loggedIn"].as_bool() {
        Some(true) => Login::Yes,
        Some(false) => Login::No,
        None => Login::Unknown,
    };
    let plan = match word("planTier") {
        tier if tier.is_empty() => word("subscriptionType"),
        tier => tier,
    };
    match login {
        Login::Yes => Account {
            login,
            account: word("email"),
            plan: plan_label(&plan),
        },
        _ => Account {
            login,
            ..Account::default()
        },
    }
}

/// `codex login status`：「Logged in using …」「Not logged in」。
fn codex_login(text: &str) -> Login {
    let lower = text.to_lowercase();
    match (lower.contains("not logged in"), lower.contains("logged in")) {
        (true, _) => Login::No,
        (false, true) => Login::Yes,
        _ => Login::Unknown,
    }
}

/// Codex 的 `auth.json` 里身份令牌的声明：邮箱和订阅（`chatgpt_plan_type`）。用 API 密钥登录的没有。
fn codex_claims(auth: &str) -> Option<(String, String)> {
    let auth: serde_json::Value = serde_json::from_str(auth).ok()?;
    let token = auth["tokens"]["id_token"].as_str()?;
    let payload = base64_url(token.split('.').nth(1)?)?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    let email = claims["email"].as_str()?.to_string();
    let plan = claims["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .unwrap_or_default();
    Some((email, plan_label(plan)))
}

/// 解 base64url（不带填充的也认）。
fn base64_url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut have) = (0u32, 0u8);
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    Some(out)
}

/// `opencode auth list`：每个存着的凭据一行，行尾写 `stored`。
fn opencode_login(text: &str) -> Login {
    let stored = (text.lines()).any(|line| line.trim_end().ends_with("stored"));
    match stored {
        true => Login::Yes,
        false => Login::No,
    }
}

/// `pi --list-models`：一张表，头一列是提供方；一家都没登录的是一段说明。账号那里写登录了哪几家。
fn pi_account(text: &str) -> Account {
    let mut rows = text.lines().map(|line| line.split_whitespace());
    let table = rows.any(|mut row| row.next() == Some("provider") && row.next() == Some("model"));
    if !table {
        return Account {
            login: match text.contains("No models available") {
                true => Login::No,
                false => Login::Unknown,
            },
            ..Account::default()
        };
    }
    let mut providers: Vec<&str> = rows.filter_map(|mut row| row.next()).collect();
    providers.dedup();
    Account {
        login: Login::Yes,
        account: providers.join(fr_core::i18n::tr("、")),
        ..Account::default()
    }
}

/// 问额度成功就是登录了；失败时说到登录的算没登录，别的（网络）不知道。
fn agy_login(code: Option<i32>, text: &str) -> Login {
    if code == Some(0) {
        return Login::Yes;
    }
    let lower = text.to_lowercase();
    match [
        "login",
        "log in",
        "sign in",
        "signin",
        "not authenticated",
        "unauthenticated",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        true => Login::No,
        false => Login::Unknown,
    }
}

/// `preset.inspect`：命令 `command` 的程序那个词认不出是哪家、是主机上的脚本或别名时，从它的内容读。
pub fn inspect(command: &str) -> Inspected {
    if fr_core::program::Program::of_command(command).is_some() {
        return Inspected::default();
    }
    let Some(word) = fr_core::task::program_word(command) else {
        return Inspected::default();
    };
    let word = word.trim_matches(['"', '\'']);
    let Some((file, text)) = script_of(word) else {
        return Inspected::default();
    };
    let Some(program) = script_program(&text) else {
        return Inspected::default();
    };
    let home = (program.config_env)
        .and_then(|var| script_home(&text, var))
        .unwrap_or_default();
    Inspected {
        file,
        program: Some(program),
        home,
    }
}

/// 程序那个词 `word` 指的脚本：文件名（别名是它自己的名字）和内容。不是脚本、找不到是 None。
fn script_of(word: &str) -> Option<(String, String)> {
    let named = |path: &Path| {
        let file = path.file_name()?.to_string_lossy().into_owned();
        Some((file, read_script(path)?))
    };
    // 写了路径的直接读
    if word.contains(['/', '\\']) {
        return named(&resolve(word).unwrap_or_else(|| PathBuf::from(word)));
    }
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if !plain {
        return None;
    }
    #[cfg(windows)]
    {
        // 照 cmd 的找法：PATH 里各个目录、PATHEXT 的各种后缀，先找到的算；先找到的是程序就不是脚本
        let env = crate::launch_env::Env::for_command("");
        let path = env.get("PATH").unwrap_or_default().to_string();
        let exts = (env.get("PATHEXT"))
            .unwrap_or(".COM;.EXE;.BAT;.CMD")
            .to_string();
        let exts: Vec<String> = match Path::new(word).extension().is_some() {
            true => vec![String::new()],
            false => (exts.split(';').map(str::to_lowercase))
                .chain([".ps1".to_string()])
                .collect(),
        };
        for dir in path.split(';').filter(|dir| !dir.trim().is_empty()) {
            for ext in &exts {
                let found = Path::new(dir.trim()).join(format!("{word}{ext}"));
                if found.is_file() {
                    return named(&found);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        // 在终端开的那种 shell 里问（别名、函数只有它知道）
        let out = crate::launch_env::run("type", word, WAIT).ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.code != Some(0) || text.trim().is_empty() {
            return None;
        }
        // 「x is /home/u/bin/x」：读那个文件；别名、函数的定义就在输出里
        let path = (text.split_whitespace().last()).filter(|last| last.starts_with('/'));
        match path {
            Some(path) => named(Path::new(path)),
            None => Some((word.to_string(), text)),
        }
    }
}

/// 读一个文本的脚本（不超过 [`SCRIPT_MAX`]、里面没有 0 字节）。
fn read_script(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > SCRIPT_MAX {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(SCRIPT_MAX).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    Some(crate::launch_env::text_of(&bytes))
}

/// 脚本里运行的程序表里的程序：一个词去掉引号、目录、`%~dp0` 这类前缀和 `.exe` 后缀以后是哪家的命令名，
/// 头一个算。注释行不看。
fn script_program(text: &str) -> Option<Program> {
    let comment = |line: &str| {
        let line = line.trim_start().to_lowercase();
        line.starts_with('#') || line.starts_with("::") || line.starts_with("rem ")
    };
    (text.lines())
        .filter(|line| !comment(line))
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || "\"'`;&|()".contains(c)))
        .find_map(|word| {
            let word = word.rsplit(['/', '\\']).next().unwrap_or(word);
            let word = (word.strip_prefix("%~dp0"))
                .or_else(|| word.strip_prefix("$PSScriptRoot"))
                .unwrap_or(word);
            Program::by_bin(word).filter(|program| *program != Program::OTHER)
        })
}

/// 脚本里给变量 `var` 设的值，写成预设里填的样子：开头的 `%USERPROFILE%`、`$HOME`、`$env:USERPROFILE`
/// 写成 `~`，主目录下的也写成 `~/…`。没设、还引用着别的变量的是 None。
fn script_home(text: &str, var: &str) -> Option<String> {
    let at = text
        .find(&format!("{var}="))
        .map(|at| at + var.len() + 1)
        .or_else(|| {
            // PowerShell：`$env:名字 = "值"`
            let at = text.find(&format!("$env:{var}"))? + "$env:".len() + var.len();
            let rest = text[at..].trim_start();
            rest.starts_with('=').then(|| text.len() - rest.len() + 1)
        })?;
    let rest = text[at..].trim_start_matches([' ', '\t']);
    let value = match rest.chars().next()? {
        quote @ ('"' | '\'') => rest[1..].split(quote).next()?,
        _ => rest
            .split(|c: char| c.is_whitespace() || "\"';&|".contains(c))
            .next()?,
    };
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let homes = [
        "%USERPROFILE%",
        "%HOME%",
        "$env:USERPROFILE",
        "$env:HOME",
        "${HOME}",
        "$HOME",
        "~",
    ];
    let rest = homes.iter().find_map(|home| {
        let rest = value
            .get(..home.len())
            .filter(|head| head.eq_ignore_ascii_case(home))?;
        let rest = &value[rest.len()..];
        (rest.is_empty() || rest.starts_with(['/', '\\'])).then_some(rest)
    });
    let home = match rest {
        Some(rest) => format!("~{}", rest.replace('\\', "/")),
        None => value.to_string(),
    };
    if home.contains(['%', '$', '`']) {
        return None;
    }
    // 写了完整路径、在主目录下的也写成 `~/…`
    Some(match home.starts_with('~') {
        true => home,
        false => shown(Path::new(&home)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "CLAUDE_CONFIG_DIR";

    fn used(dir: &str, asks: bool) -> Used {
        Used {
            dirs: [(DIR.to_string(), tidy(Program::CLAUDE, DIR, dir))].into(),
            asks,
        }
    }

    fn command(own: &str, used: &Used, presets: &[Preset]) -> String {
        let own = (!own.is_empty()).then(|| SessionStart::command(own));
        start_of(own, "claude", Some(used), presets)
            .unwrap()
            .command
    }

    fn preset(id: &str, command: &str, home: &str) -> Preset {
        Preset {
            id: format!("custom-{id}"),
            name: id.to_string(),
            command: command.to_string(),
            home: home.to_string(),
            ..fr_core::preset::builtin_of("claude").unwrap()
        }
    }

    #[test]
    fn 接着会话里的程序_照它用着的账号开() {
        let (b, plain) = (used("~/.claude-b", false), used("", false));
        let own = "CLAUDE_CONFIG_DIR=~/.claude-b claude --model opus";
        assert_eq!(command(own, &b, &[]), own, "没换的原样");
        assert_eq!(command(own, &plain, &[]), "claude --model opus");
        assert_eq!(command("claude --model opus", &b, &[]), own);
        // 引用着主目录的也是同一个
        let home = "CLAUDE_CONFIG_DIR=$HOME/.claude-b/ claude";
        assert_eq!(command(home, &b, &[]), home);
        // 路径里有空格的加引号
        let spaced = used("~/my claude", false);
        assert_eq!(
            command("claude", &spaced, &[]),
            r#"CLAUDE_CONFIG_DIR="$HOME/my claude" claude"#
        );
        // `--settings` 里写死了别的、包装脚本写着别的：命令前面换了也不管用，不照它
        let bare = "CLAUDE_CONFIG_DIR=~/.claude-b claude";
        let fixed = r#"claude --settings '{"env":{"CLAUDE_CONFIG_DIR":"~/.claude-c"}}'"#;
        assert_eq!(command(fixed, &b, &[]), bare);
        assert_eq!(command(fixed, &used("~/.claude-c", false), &[]), fixed);
        let script = "KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR=~/.claude-c claude-c";
        assert_eq!(command(script, &b, &[]), bare);
        assert_eq!(command(script, &used("~/.claude-c", false), &[]), script);
        // 不是绝对路径的说不准是哪儿，不写进去
        assert_eq!(command("claude", &used("conf", false), &[]), "claude");
    }

    #[test]
    fn 手动运行的_照用同一个目录的预设() {
        let (b, plain) = (used("~/.claude-b", false), used("", false));
        let skip = "claude --dangerously-skip-permissions";
        let presets = [
            preset("跳过", skip, "~/.claude-b"),
            preset("乙", "claude --model opus", "~/.claude-b"),
            preset("默认", "claude --model haiku", ""),
        ];
        let start = start_of(None, "claude", Some(&b), &presets).unwrap();
        assert_eq!(start.name, "乙", "写着「全部跳过」的不拿来用");
        assert_eq!(
            start.command,
            "CLAUDE_CONFIG_DIR=~/.claude-b claude --model opus"
        );
        // 默认目录的照内置的预设，不照自己加的
        let start = start_of(None, "claude", Some(&plain), &presets).unwrap();
        assert_eq!(start.command, "claude");
        // 没有用这个目录的预设
        let other = used("~/.claude-z", false);
        assert_eq!(
            command("", &other, &presets),
            "CLAUDE_CONFIG_DIR=~/.claude-z claude"
        );
        // 开会话的是别的程序：当作手动运行的
        assert_eq!(command("codex", &plain, &presets), "claude");
        // 不知道用着哪个：照开它的，没有的照这个程序的预设
        let own = SessionStart::command("claude --model opus");
        let kept = start_of(Some(own.clone()), "claude", None, &presets);
        assert_eq!(kept, Some(own));
        assert!(start_of(None, "claude", None, &presets).is_some());
    }

    #[test]
    fn 重新运行时要确认的_恢复也不带全部跳过() {
        let own = "claude --dangerously-skip-permissions --model opus";
        assert_eq!(command(own, &used("", false), &[]), own);
        assert_eq!(command(own, &used("", true), &[]), "claude --model opus");
        let b = used("~/.claude-b", true);
        assert_eq!(
            command(own, &b, &[]),
            "CLAUDE_CONFIG_DIR=~/.claude-b claude --model opus"
        );
        // 在运行环境里的原样：里面的目录和外面的对不上
        let boxed = SessionStart {
            runner: Some(fr_core::runners::Picked {
                runner: "docker-runner/image".into(),
                ..Default::default()
            }),
            ..SessionStart::command(own)
        };
        let kept = start_of(Some(boxed.clone()), "claude", Some(&b), &[]);
        assert_eq!(kept, Some(boxed));
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn 读得到在跑的进程用着哪个目录() {
        let argv = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let of = |args: &[&str]| Used::of(Program::CLAUDE, std::process::id(), &argv(args));
        let asks = of(&["claude"]).unwrap();
        assert!(asks.asks);
        assert!(asks.dirs.contains_key(DIR));
        assert!(
            !of(&["claude", "--dangerously-skip-permissions"])
                .unwrap()
                .asks
        );
        // `--settings` 里的优先
        let set = r#"{"env":{"CLAUDE_CONFIG_DIR":"~/.claude-b"}}"#;
        let set = of(&["claude", "--settings", set]).unwrap();
        assert_eq!(set.home(Program::CLAUDE), "~/.claude-b");
        assert!(!of(&[]).unwrap().asks, "读不到参数的不说它要确认");
    }

    #[test]
    fn 认登录状态和账号() {
        let yes = claude_account(
            r#"note
{"loggedIn": true, "authMethod": "claude.ai", "email": "dev@example.com", "subscriptionType": "max", "planTier": "max_5x"}"#,
        );
        assert_eq!(
            (yes.login, yes.account.as_str(), yes.plan.as_str()),
            (Login::Yes, "dev@example.com", "Max 5x")
        );
        let old = claude_account(r#"{"loggedIn": true, "subscriptionType": "pro"}"#);
        assert_eq!((old.login, old.plan.as_str()), (Login::Yes, "Pro"));
        assert_eq!(claude_account("{\"loggedIn\": false}").login, Login::No);
        assert_eq!(
            claude_account("error: unknown command").login,
            Login::Unknown
        );
        assert_eq!(codex_login("Logged in using ChatGPT\n"), Login::Yes);
        assert_eq!(codex_login("Not logged in\n"), Login::No);
        assert_eq!(codex_login(""), Login::Unknown);
        let listed = "OpenAI            OpenAI                      stored\n";
        assert_eq!(opencode_login(listed), Login::Yes);
        assert_eq!(opencode_login("\n"), Login::No);
        assert_eq!(agy_login(Some(0), "{}"), Login::Yes);
        assert_eq!(agy_login(Some(1), "Please sign in first"), Login::No);
        assert_eq!(agy_login(Some(1), "dial tcp: i/o timeout"), Login::Unknown);
        let pi = |text: &str| {
            let found = pi_account(text);
            (found.login, found.account)
        };
        let table =
            "provider  model    context\nopenai    gpt-4.1  1.0M\nopenai    o3       200K\n";
        assert_eq!(pi(table), (Login::Yes, "openai".into()));
        assert_eq!(pi("No models available. Use /login").0, Login::No);
        assert_eq!(pi("Error: boom").0, Login::Unknown);
    }

    #[test]
    fn codex_的账号读身份令牌里的声明() {
        // {"email":"dev@example.com","https://api.openai.com/auth":{"chatgpt_plan_type":"plus"}}
        let payload = "eyJlbWFpbCI6ImRldkBleGFtcGxlLmNvbSIsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X3BsYW5fdHlwZSI6InBsdXMifX0";
        let auth = format!(r#"{{"tokens":{{"id_token":"aGVhZA.{payload}.c2ln"}}}}"#);
        assert_eq!(
            codex_claims(&auth),
            Some(("dev@example.com".to_string(), "Plus".to_string()))
        );
        // 用 API 密钥登录的没有令牌
        assert_eq!(codex_claims(r#"{"OPENAI_API_KEY":"sk-x"}"#), None);
        assert_eq!(codex_claims("not json"), None);
        assert_eq!(base64_url("aGk_").unwrap(), b"hi?");
        assert_eq!(base64_url("aGk").unwrap(), b"hi");
        assert!(base64_url("a b").is_none());
    }

    #[test]
    fn 从包装脚本读出程序和配置目录() {
        let cmd = "@echo off\r\nsetlocal DisableDelayedExpansion\r\nrem claude 的副号\r\nset \"CLAUDE_CONFIG_DIR=%USERPROFILE%\\.claude-work\"\r\n\"%~dp0claude.exe\" %*\r\nexit /b %errorlevel%\r\n";
        assert_eq!(script_program(cmd), Some(Program::CLAUDE));
        assert_eq!(
            script_home(cmd, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("~/.claude-work")
        );
        let sh = "#!/bin/sh\n# codex for the team\nexport CODEX_HOME=\"$HOME/.codex-team\"\nexec /usr/local/bin/codex \"$@\"\n";
        assert_eq!(script_program(sh), Some(Program::CODEX));
        assert_eq!(
            script_home(sh, "CODEX_HOME").as_deref(),
            Some("~/.codex-team")
        );
        let alias = "claude-work is aliased to `CLAUDE_CONFIG_DIR=~/.claude-work claude'\n";
        assert_eq!(script_program(alias), Some(Program::CLAUDE));
        assert_eq!(
            script_home(alias, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("~/.claude-work")
        );
        let ps = "$env:CLAUDE_CONFIG_DIR = \"$env:USERPROFILE\\.claude work\"\n& claude @args\n";
        assert_eq!(script_program(ps), Some(Program::CLAUDE));
        assert_eq!(
            script_home(ps, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("~/.claude work")
        );
        // 没设目录、引用着别的变量：只认程序
        assert_eq!(
            script_home("exec claude \"$@\"\n", "CLAUDE_CONFIG_DIR"),
            None
        );
        assert_eq!(
            script_home(
                "CLAUDE_CONFIG_DIR=$XDG_DATA_HOME/cc claude\n",
                "CLAUDE_CONFIG_DIR"
            ),
            None
        );
        // 不运行程序表里的程序、只在注释里提到
        assert_eq!(
            script_program("#!/bin/sh\n# like claude\nnpm run dev\n"),
            None
        );
        // 主目录下的完整路径也写成 ~/…
        let full = format!("CLAUDE_CONFIG_DIR={}/.cc claude", fr_core::dir::home());
        assert_eq!(
            script_home(&full, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("~/.cc")
        );
    }

    #[test]
    fn 名字相近_里面有它的配置的目录才列() {
        let home = crate::files::tests::TempDir::new();
        let put = |path: &str| {
            let path = home.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}").unwrap();
        };
        for path in [
            ".pi/settings.json",
            ".pi-work/settings.json",
            ".pi-cache/index.db",
            ".codex-team/auth.json",
        ] {
            put(path);
        }
        let near = |program: Program, name: &str| -> Vec<String> {
            (nearby(program, &home.0, name).iter())
                .map(|dir| dir.strip_prefix(&home.0).unwrap())
                .map(|dir| dir.to_string_lossy().replace('\\', "/"))
                .collect()
        };
        assert_eq!(near(Program::PI, ".pi"), [".pi-work"]);
        assert_eq!(near(Program::CODEX, ".codex"), [".codex-team"]);
        // 默认的在下一层的（`.pi/agent`）：两层都看
        for path in ["agent", "agent-work"] {
            put(&format!(".pi/{path}/settings.json"));
        }
        assert_eq!(
            near(Program::PI, ".pi/agent"),
            [".pi/agent-work", ".pi-work"]
        );
    }

    #[test]
    fn 目录写成波浪号开头的样子_比的时候不看末尾的分隔符() {
        let home = PathBuf::from(fr_core::dir::home());
        assert_eq!(shown(&home), "~");
        assert_eq!(shown(&home.join(".claude-work")), "~/.claude-work");
        assert_eq!(shown(&home.join("a").join("b")), "~/a/b");
        // 同一个目录的几种写法是同一个登录，默认的是空串
        let work = home.join(".claude-work").to_string_lossy().into_owned();
        for text in [&work, "~/.claude-work", "$HOME/.claude-work/"] {
            assert_eq!(plain(Program::CLAUDE, text), "~/.claude-work");
        }
        assert_eq!(plain(Program::CODEX, "~/.codex/"), "");
        assert_eq!(plain(Program::CODEX, "work/codex"), "work/codex");
        assert_eq!(resolve("~/.claude-work"), Some(home.join(".claude-work")));
        assert_eq!(resolve("rel/dir"), None);
        assert_eq!(resolve("$OTHER/x"), None);
        assert_eq!(
            key(&home.join("x")),
            key(&PathBuf::from(format!("{}/", home.join("x").display())))
        );
        assert_eq!(default_dir(Program::OPENCODE), None);
        assert!(default_dir(Program::CLAUDE).is_some());
        assert!(
            homes(&HomesAsk {
                program: Program::OPENCODE,
                home: String::new(),
                refresh: false
            })
            .items
            .is_empty()
        );
    }
}
