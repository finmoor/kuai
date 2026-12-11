//! 订阅额度（`quota.get`，见 [`fr_core::quota`]）。
//!
//! 客户端给的预设按运行时的环境分成登录（[`Login`]：程序加配置目录），每个登录启动一次程序问：
//! Claude Code 用控制请求 `get_usage`，Codex 用 `account/rateLimits/read`，Antigravity CLI 用
//! `agy usage --json`。读到的存 [`KEPT`] 秒（读失败的 [`RETRY`] 秒后再试）；同一个订阅的几个登录
//! （Claude Code 按组织、Codex 按账号认）合成一项。开着的对话会话每轮结束时读到的交给 [`update`]。
//! 读失败时留着上次读到的，带上原因；从没读到过的（没装、没登录）不列。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::quota::{Account, Program, Quota, QuotaAsk, Window, parse_time, span_of};
use fr_core::tf;
use serde_json::Value;

use super::{lock, now_ms};

/// 读到的存多久（秒）
const KEPT: u64 = 300;
/// 读失败的过多久再试（秒）
const RETRY: u64 = 60;
/// `agy usage --json` 最多等多久
const AGY_WAIT: Duration = Duration::from_secs(30);
/// agy 每运行一次在 `~/.gemini/antigravity-cli/log/` 留一个日志、从不清理，几分钟问一次会越积越多：
/// 问额度时不写（这样它会在 `crashes/` 留一个空文件，最多两个，下次正常启动时自己删掉）
const AGY_ARGS: &str = match cfg!(windows) {
    true => "--log-file NUL usage --json",
    false => "--log-file /dev/null usage --json",
};

/// [`Login::home`] 以它开头的：Claude Code 预设的 `--settings` 是相对路径或读不出来，配置目录随运行
/// 的目录变，算不出是哪个登录（后面接着命令，各条分开）。不去读，有对话会话读到的照用。
const UNSURE: &str = "?";

/// 一个登录：程序加上它用的配置目录（`CLAUDE_CONFIG_DIR`、`CODEX_HOME`；没设是空的）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Login {
    pub program: Program,
    pub home: String,
}

impl Login {
    /// 预设命令 `command` 运行时的登录：命令前面设的、Claude Code `--settings` 里设的、终端环境里的
    /// 配置目录，先找到的算。
    pub(crate) fn of(program: Program, command: &str) -> Login {
        let var = match program {
            Program::Claude => "CLAUDE_CONFIG_DIR",
            Program::Codex => "CODEX_HOME",
            Program::Agy => {
                return Login {
                    program,
                    home: String::new(),
                };
            }
        };
        if program == Program::Claude && fr_core::task::command_settings_unreadable(command, None) {
            return Login {
                program,
                home: format!("{UNSURE}{command}"),
            };
        }
        let settings = match program {
            Program::Claude => fr_core::task::command_settings_env(command, None),
            _ => Vec::new(),
        };
        let home = settings
            .into_iter()
            .rev()
            .find(|(name, _)| name == var)
            .map(|(_, value)| value)
            .or_else(|| {
                crate::launch_env::Env::for_command(command)
                    .get(var)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        Login { program, home }
    }
}

/// 读到的一次。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Read {
    /// 认同一个订阅用的（Claude Code 是组织、Codex 是账号）；不发给客户端
    pub identity: String,
    pub plan: String,
    pub windows: Vec<Window>,
    pub extra_usage: Option<bool>,
    pub resets_left: Option<u32>,
}

#[derive(Debug, Default)]
struct Entry {
    /// 读到的和什么时候读到的（秒）
    read: Option<(u64, Read)>,
    /// 最近一次读失败的原因
    error: String,
    /// 最近一次去读的时刻（秒）
    tried: u64,
}

fn cache() -> &'static Mutex<HashMap<Login, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<Login, Entry>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// 每个登录一把锁：几个窗口同时要时只启动一次程序。
fn probe_lock(login: &Login) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<Login, Arc<Mutex<()>>>>> = OnceLock::new();
    lock(LOCKS.get_or_init(Mutex::default))
        .entry(login.clone())
        .or_default()
        .clone()
}

fn now() -> u64 {
    now_ms() / 1000
}

/// 该不该再去读一次。
fn due(login: &Login, now: u64) -> bool {
    let cache = lock(cache());
    let Some(entry) = cache.get(login) else {
        return true;
    };
    let wait = match entry.read.is_some() && entry.error.is_empty() {
        true => KEPT,
        false => RETRY,
    };
    now.saturating_sub(entry.tried) >= wait
}

/// `quota.get`。
pub(crate) fn get(ask: &QuotaAsk) -> Quota {
    // 按登录分组，照预设的先后
    let mut logins: Vec<(Login, String, Vec<String>)> = Vec::new();
    for source in &ask.sources {
        let login = Login::of(source.program, &source.command);
        match logins.iter_mut().find(|(other, _, _)| *other == login) {
            Some((_, _, names)) => {
                if !names.contains(&source.name) {
                    names.push(source.name.clone());
                }
            }
            None => logins.push((login, source.command.clone(), vec![source.name.clone()])),
        }
    }
    let now = now();
    let force = ask.refresh;
    let jobs: Vec<_> = logins
        .iter()
        .filter(|(login, _, _)| force || due(login, now))
        .map(|(login, command, _)| {
            let (login, command) = (login.clone(), command.clone());
            std::thread::spawn(move || refresh(&login, &command, force))
        })
        .collect();
    for job in jobs {
        let _ = job.join();
    }
    let cache = lock(cache());
    Quota {
        // 问完以后的（上面的 `now` 是开始问的时候）
        now: now_ms() / 1000,
        ..merged(&logins, &cache)
    }
}

/// 去读一个登录的额度，记下来。别的请求刚读过的（等锁时）不再读，`force` 时照读。
fn refresh(login: &Login, command: &str, force: bool) {
    let guard = probe_lock(login);
    let _held = lock(&guard);
    if !force && !due(login, now()) {
        return;
    }
    let result = match login.home.starts_with(UNSURE) {
        true => Err(anyhow!(tr(
            "预设的 --settings 读不出来（相对路径请改成绝对路径），无法确定 Claude Code 的配置目录"
        ))),
        false => probe(login.program, command),
    };
    let now = now();
    let mut cache = lock(cache());
    let entry = cache.entry(login.clone()).or_default();
    entry.tried = now;
    match result {
        Ok(read) => {
            entry.read = Some((now, read));
            entry.error.clear();
        }
        Err(err) => {
            let reason = format!("{err:#}");
            // 原因变了才记：没装的程序每次问都失败，日志会越积越多
            if entry.error != reason {
                let who = match login.home.is_empty() {
                    true => format!("{:?}", login.program),
                    false => format!("{:?} {}", login.program, login.home),
                };
                crate::daemon::log(&format!("读额度失败（{who}）：{reason}"));
            }
            entry.error = reason;
        }
    }
}

/// 启动程序问一次。设了代理、还没就绪的不问（问也是失败），留着上次的、写明原因。
fn probe(program: Program, command: &str) -> Result<Read> {
    if let Some(proxy) = crate::proxy::blocked() {
        bail!("{}", tf!("代理 {proxy} 尚未就绪", proxy = proxy.as_str()));
    }
    match program {
        Program::Claude => {
            let (init, usage) = super::claude::usage(command)?;
            claude_read(&init, &usage)
        }
        Program::Codex => {
            let (account, limits) = super::codex::usage(command)?;
            codex_read(&account, &limits)
        }
        Program::Agy => {
            let mut output = crate::launch_env::run(command, AGY_ARGS, AGY_WAIT)?;
            // 找不到命令：sh 是 127，cmd 是 9009
            if matches!(output.code, Some(127 | 9009)) {
                let program = fr_core::task::program_word(command)
                    .map(fr_core::task::program_name)
                    .unwrap_or_default();
                bail!(
                    "{}",
                    tf!("未找到 {program} 命令", program = program.as_str())
                );
            }
            // 不认 `--log-file` 的（参数不对，Go 的 flag 退出码是 2）照普通的写法再问一次
            if output.code == Some(2) && output.stdout.is_empty() {
                output = crate::launch_env::run(command, "usage --json", AGY_WAIT)?;
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let value: Value =
                serde_json::from_str(text.trim()).map_err(|_| match output.stderr.trim() {
                    "" => anyhow!("{}", tr("无法读取额度")),
                    tail => anyhow!("{tail}"),
                })?;
            agy_read(&value)
        }
    }
}

/// 缓存里的 → 回答：照登录的先后，同一个订阅合成一项（名字用先出现的那个预设的，读数用最近读到的
/// 那个登录的）。
fn merged(logins: &[(Login, String, Vec<String>)], cache: &HashMap<Login, Entry>) -> Quota {
    let mut accounts: Vec<(String, Account)> = Vec::new();
    for (login, _, names) in logins {
        let Some(entry) = cache.get(login) else {
            continue;
        };
        let Some((at, read)) = &entry.read else {
            continue;
        };
        let key = match read.identity.is_empty() {
            true => format!("{:?}/{}", login.program, login.home),
            false => format!("{:?}#{}", login.program, read.identity),
        };
        // 短的档在前（5 小时、每天、每周），同样长的不分模型的在前
        let mut windows = read.windows.clone();
        windows.sort_by_key(|window| (window.minutes, !window.scope.is_empty()));
        if let Some((_, account)) = accounts.iter_mut().find(|(other, _)| *other == key) {
            for name in names {
                if account.name != *name && !account.also.contains(name) {
                    account.also.push(name.clone());
                }
            }
            // 同一个订阅的另一个登录读得更近：用它的
            if *at > account.read {
                account.plan = read.plan.clone();
                account.windows = windows;
                account.extra_usage = read.extra_usage;
                account.resets_left = read.resets_left;
                account.read = *at;
                account.error = entry.error.clone();
            }
            continue;
        }
        let Some((first, rest)) = names.split_first() else {
            continue;
        };
        accounts.push((
            key,
            Account {
                program: login.program,
                name: first.clone(),
                also: rest.to_vec(),
                plan: read.plan.clone(),
                windows,
                extra_usage: read.extra_usage,
                resets_left: read.resets_left,
                read: *at,
                error: entry.error.clone(),
            },
        ));
    }
    Quota {
        accounts: accounts.into_iter().map(|(_, account)| account).collect(),
        now: 0,
    }
}

/// 开着的对话会话读到的额度（每轮结束时）：记进去，下次 `quota.get` 直接用。没带的（Codex 的推送
/// 里没有重置次数、订阅）照旧。算登录要读终端的环境（Linux 上头一次要起登录 shell），另开线程做，
/// 不耽误会话。
pub(crate) fn update(program: Program, command: String, read: Read) {
    if read.windows.is_empty() || command.trim().is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let login = Login::of(program, &command);
        let now = now();
        let mut cache = lock(cache());
        let entry = cache.entry(login).or_default();
        let old = entry.read.take().map(|(_, read)| read).unwrap_or_default();
        let pick = |new: &str, old: String| match new.is_empty() {
            true => old,
            false => new.to_string(),
        };
        entry.read = Some((
            now,
            Read {
                identity: pick(&read.identity, old.identity),
                plan: pick(&read.plan, old.plan),
                windows: read.windows,
                extra_usage: read.extra_usage.or(old.extra_usage),
                resets_left: read.resets_left.or(old.resets_left),
            },
        ));
        entry.error.clear();
        entry.tried = now;
    });
}

/// 百分数 → 0～100 的整数（往上取：99.3 算 100，和 Claude Code 自己显示的一样）。
fn percent(used: f64) -> u8 {
    used.ceil().clamp(0., 100.) as u8
}

/// 订阅的写法：`max` → Max，`Claude Max` → Max。
fn plan_name(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.strip_prefix("Claude ").unwrap_or(raw);
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Claude Code 的 `initialize`、`get_usage` 回答 → 额度。新的 `rate_limits.limits` 里有各档（只算某个
/// 模型的那档带模型名）；没有它时看 `five_hour`、`seven_day`。
pub(crate) fn claude_read(init: &Value, usage: &Value) -> Result<Read> {
    let limits = &usage["rate_limits"];
    let mut windows: Vec<Window> = limits["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let used = item["percent"]
                .as_f64()
                .or_else(|| item["percent_precise"].as_f64())?;
            let (span, minutes) = match item["group"].as_str() {
                Some("session") => ("5h", 300),
                Some("weekly") => ("7d", 10_080),
                Some("daily") => ("1d", 1440),
                _ => return None,
            };
            Some(Window {
                span: span.to_string(),
                scope: item["scope"]["model"]["display_name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                used: percent(used),
                resets: item["resets_at"].as_str().and_then(parse_time),
                minutes,
            })
        })
        .collect();
    if windows.is_empty() {
        let old = [
            ("five_hour", "5h", 300, ""),
            ("seven_day", "7d", 10_080, ""),
            ("seven_day_opus", "7d", 10_080, "Opus"),
            ("seven_day_sonnet", "7d", 10_080, "Sonnet"),
        ];
        windows = old
            .into_iter()
            .filter_map(|(key, span, minutes, scope)| {
                let window = &limits[key];
                let used = window["utilization"].as_f64()?;
                Some(Window {
                    span: span.to_string(),
                    scope: scope.to_string(),
                    used: percent(used),
                    resets: window["resets_at"].as_str().and_then(parse_time),
                    minutes,
                })
            })
            .collect();
    }
    if windows.is_empty() {
        bail!("{}", tr("未返回额度数据"));
    }
    let plan = usage["subscription_type"]
        .as_str()
        .or_else(|| init["account"]["subscriptionType"].as_str())
        .unwrap_or_default();
    Ok(Read {
        identity: init["stored_login_organization_uuid"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        plan: plan_name(plan),
        windows,
        extra_usage: limits["extra_usage"]["is_enabled"].as_bool(),
        resets_left: None,
    })
}

/// Codex 的 `rateLimits`（`account/rateLimits/read` 回的、`account/rateLimits/updated` 推的）→ 各档。
/// 没写长度的：前一个是 5 小时，后一个是每周。
pub(crate) fn codex_windows(rate: &Value) -> Vec<Window> {
    [("primary", 300), ("secondary", 10_080)]
        .into_iter()
        .filter_map(|(key, fallback)| {
            let window = &rate[key];
            let used = window["usedPercent"].as_f64()?;
            let minutes = window["windowDurationMins"].as_u64().unwrap_or(fallback);
            Some(Window {
                span: span_of(minutes),
                scope: String::new(),
                used: percent(used),
                resets: window["resetsAt"].as_u64(),
                minutes: u32::try_from(minutes).unwrap_or(0),
            })
        })
        .collect()
}

/// Codex 的 `account/read`、`account/rateLimits/read` 回答 → 额度。
pub(crate) fn codex_read(account: &Value, limits: &Value) -> Result<Read> {
    let who = &account["account"];
    if who.is_null() {
        bail!("{}", tr("未登录"));
    }
    let rate = &limits["rateLimits"];
    let windows = codex_windows(rate);
    if windows.is_empty() {
        bail!("{}", tr("未返回额度数据"));
    }
    let plan = rate["planType"]
        .as_str()
        .or_else(|| who["planType"].as_str())
        .unwrap_or_default();
    let identity = who["email"]
        .as_str()
        .or_else(|| limits["accountId"].as_str())
        .unwrap_or_default();
    Ok(Read {
        identity: identity.to_string(),
        plan: plan_name(plan),
        windows,
        extra_usage: None,
        resets_left: limits["rateLimitResetCredits"]["availableCount"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok()),
    })
}

/// 开着的 Codex 会话读到、收到的 `rateLimits` → [`update`]。
pub(crate) fn codex_update(command: &str, rate: &Value) {
    let plan = rate["planType"].as_str().unwrap_or_default();
    update(
        Program::Codex,
        command.to_string(),
        Read {
            plan: plan_name(plan),
            windows: codex_windows(rate),
            ..Read::default()
        },
    );
}

/// `agy usage --json` 的输出 → 额度。一组模型共用 5 小时、每周两档；只有一组时组名当订阅写，
/// 几组时写在各档上。
pub(crate) fn agy_read(output: &Value) -> Result<Read> {
    if let Some(status) = output["status"].as_str()
        && status != "SUCCESS"
    {
        let text = output["response"].as_str().unwrap_or(status).trim();
        bail!("{text}");
    }
    let groups: Vec<&Value> = output["command"]["data"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let short = |group: &Value| {
        let name = group["name"].as_str().unwrap_or_default();
        name.strip_suffix(" Models")
            .unwrap_or(name)
            .trim()
            .to_string()
    };
    let many = groups.len() > 1;
    let windows: Vec<Window> = groups
        .iter()
        .flat_map(|group| {
            let scope = match many {
                true => short(group),
                false => String::new(),
            };
            group["buckets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |bucket| {
                    let left = bucket["remaining_fraction"].as_f64()?;
                    let (span, minutes) = match bucket["window"].as_str() {
                        Some("5h") => ("5h", 300),
                        Some("weekly") => ("7d", 10_080),
                        Some("daily") => ("1d", 1440),
                        _ => return None,
                    };
                    Some(Window {
                        span: span.to_string(),
                        scope: scope.clone(),
                        used: percent(((1. - left) * 100.).max(0.) - 1e-9),
                        resets: bucket["reset_time"].as_str().and_then(parse_time),
                        minutes,
                    })
                })
        })
        .collect();
    if windows.is_empty() {
        bail!("{}", tr("未返回额度数据"));
    }
    Ok(Read {
        identity: "agy".to_string(),
        plan: match many {
            true => String::new(),
            false => groups.first().map(|group| short(group)).unwrap_or_default(),
        },
        windows,
        extra_usage: None,
        resets_left: None,
    })
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod tests;
