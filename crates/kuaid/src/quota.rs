//! 订阅额度（`quota.get`，见 [`fr_core::quota`]）。
//!
//! 客户端给的预设按运行时的环境分成登录（[`Login`]：程序加配置目录），每个登录问一次：这家程序的
//! agent 实现查（[`crate::native::Native::quota`]；Claude Code、Codex 各起一次程序问），没有实现的
//! Antigravity CLI 运行 `agy usage --json`。隔多久查一次、查不查由主机上的设置定
//! （[`fr_core::store::Store::quota_minutes`]），期间用存着的；读失败的 [`RETRY`] 秒后再试，接连失败的越等越久；
//! 同一个订阅的几个登录（Claude Code 按组织、Codex 按账号认）合成一项。
//! 读失败时留着上次读到的，带上原因；从没读到过的（没装、没登录）另放在 [`Quota::missed`]。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::program::{Program, Quota as Kind};
use fr_core::quota::{Account, Quota, QuotaAsk, Reset, ResetAsk, Source, Window, parse_time};
use fr_core::tf;
use serde_json::Value;

use crate::native::Native;

/// 读失败的过多久再试（秒）：接连失败的每次翻倍，不超过设的间隔
const RETRY: u64 = 60;
/// 同一家程序同时最多问几个登录：问一个起一次程序，一起问会占满这家的插件
const AT_ONCE: usize = 2;
/// `agy usage --json` 最多等多久
const AGY_WAIT: Duration = Duration::from_secs(30);

/// [`Login::home`] 以它开头的：Claude Code 预设的 `--settings` 是相对路径或读不出来，配置目录随运行
/// 的目录变，算不出是哪个登录（后面接着命令，各条分开）。不去读。
const UNSURE: &str = "?";

/// 一个登录：程序加上它用的配置目录（`CLAUDE_CONFIG_DIR`、`CODEX_HOME`；写法见 [`crate::homes::plain`]，
/// 默认的是空的）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Login {
    pub program: Program,
    pub home: String,
}

impl Login {
    /// 预设命令 `command` 运行时的登录：命令前面设的、Claude Code `--settings` 里设的、终端环境里的
    /// 配置目录，先找到的算。
    pub(crate) fn of(program: Program, command: &str) -> Login {
        // 配置目录的环境变量（程序表的 `config_env`）；没有的只有一个登录
        let Some(var) = program.config_env else {
            return Login {
                program,
                home: String::new(),
            };
        };
        if program.settings && fr_core::task::command_settings_unreadable(command, None) {
            return Login {
                program,
                home: format!("{UNSURE}{command}"),
            };
        }
        let settings = match program.settings {
            true => fr_core::task::command_settings_env(command, None),
            false => Vec::new(),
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
        Login {
            program,
            home: crate::homes::plain(program, &home),
        }
    }

    /// 正在跑的进程 `pid`（参数是 `argv`）用的登录：`--settings` 里设的、它的环境变量里的配置目录。读不到
    /// 它的环境时照开它的命令 `command`（[`Login::of`]）。
    pub(crate) fn running(program: Program, pid: u32, argv: &[String], command: &str) -> Login {
        match crate::homes::Used::of(program, pid, argv) {
            Some(used) => Login {
                program,
                home: used.home(program),
            },
            None => Self::of(program, command),
        }
    }
}

/// 读到的一次。
pub(crate) type Read = fr_plugin::proto::QuotaRead;

/// 这个登录存着的额度，换成对话里的各项用量（输入框上方的提示看它）。没读过的是空的；已经过了重置
/// 时刻的不算（存着的是重置前的）。只看存着的，不去读。
pub(crate) fn limits(login: &Login) -> Vec<fr_core::agent::Limit> {
    let now = now();
    let cache = lock(cache());
    let Some((_, read)) = cache.get(login).and_then(|entry| entry.read.as_ref()) else {
        return Vec::new();
    };
    (read.windows.iter())
        .filter(|window| window.resets.is_none_or(|at| at > now))
        .map(|window| fr_core::agent::Limit {
            name: match window.scope.is_empty() {
                true => window.span.clone(),
                false => format!("{}_{}", window.span, window.scope),
            },
            label: String::new(),
            used: window.used,
            resets: window.resets,
        })
        .collect()
}

/// 去读一次这个登录的额度：用满的几项都重置是什么时候（见 [`latest`]），可能已经过了；读不到的是 None。
pub(crate) fn resets(native: &Native, login: &Login, command: &str) -> Option<u64> {
    refresh(native, login, command, None);
    let cache = lock(cache());
    let entry = cache.get(login).filter(|entry| entry.failed.is_none())?;
    let (_, read) = entry.read.as_ref()?;
    latest(&read.windows, now())
}

/// 用了这么多的算满了：刚用完时数还没更新
const NEAR: u8 = 90;

/// 先看管全部模型的几项，再看只管一个模型的；没有一项满的照快满的那一项（[`NEAR`]）；都还早的是已经重置
/// 过了，就是现在。
fn latest(windows: &[fr_core::quota::Window], now: u64) -> Option<u64> {
    let full = |scoped: bool| {
        (windows.iter())
            .filter(|window| window.used >= 100 && window.scope.is_empty() != scoped)
            .filter_map(|window| window.resets)
            .max()
    };
    full(false).or_else(|| full(true)).or_else(|| {
        let most = windows.iter().max_by_key(|window| window.used)?;
        match most.used >= NEAR {
            true => most.resets,
            false => Some(now),
        }
    })
}

#[derive(Debug, Default)]
struct Entry {
    /// 读到的和什么时候读到的（秒）
    read: Option<(u64, Read)>,
    /// 最近一次读失败的原因；写出来时才照看的人的语言翻译（见 [`Entry::error`]）
    failed: Option<anyhow::Error>,
    /// 最近一次去读的时刻（秒）
    tried: u64,
    /// 接连失败了几次
    fails: u32,
}

impl Entry {
    /// 最近一次读失败的原因；没失败是空的。
    fn error(&self) -> String {
        (self.failed.as_ref()).map_or(String::new(), |err| format!("{err:#}"))
    }

    /// 离上次去读该隔多久（秒）。`every` 是设的间隔（分钟）。
    fn wait(&self, every: u32) -> u64 {
        let every = u64::from(every) * 60;
        match self.fails {
            0 => every,
            fails => (RETRY << (fails - 1).min(12)).min(every.max(RETRY)),
        }
    }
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

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

fn now() -> u64 {
    now_ms() / 1000
}

/// 该不该再去读一次。
fn due(login: &Login, now: u64, every: u32) -> bool {
    (lock(cache()).get(login))
        .is_none_or(|entry| now.saturating_sub(entry.tried) >= entry.wait(every))
}

/// 插件换了、设置改了：存着的不算新的了，下次要时重读。
pub(crate) fn recheck() {
    for entry in lock(cache()).values_mut() {
        entry.tried = 0;
    }
}

/// `quota.get`。`every` 是隔多少分钟查一次，关了的是 None：不查，也不回存着的（人点名要重新读的除外）。
pub(crate) fn get(native: &Native, ask: &QuotaAsk, every: Option<u32>) -> Quota {
    if every.is_none() && !ask.refresh {
        return Quota {
            now: now(),
            ..Quota::default()
        };
    }
    let every = every.unwrap_or(fr_core::store::QUOTA_EVERY);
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
    let mut waiting: HashMap<Program, Vec<(&Login, &str)>> = HashMap::new();
    for (login, command, _) in &logins {
        if force || due(login, now, every) {
            (waiting.entry(login.program).or_default()).push((login, command));
        }
    }
    each(waiting.into_values(), AT_ONCE, |(login, command)| {
        refresh(native, login, command, (!force).then_some(every))
    });
    let mut quota = merged(&logins, &lock(cache()));
    for account in &mut quota.accounts {
        if account.more.resets_left.unwrap_or(0) == 0 || !native.quota_resets_by(account.program) {
            account.resets_from = None;
        }
    }
    // 问完以后的（上面的 `now` 是开始问的时候）
    quota.now = now_ms() / 1000;
    quota
}

/// `quota.reset`：用掉 `ask` 那个登录的一张重置卡，再读一次额度。
pub(crate) fn reset(native: &Native, ask: &ResetAsk) -> Result<Reset> {
    let source = &ask.source;
    let login = Login::of(source.program, &source.command);
    if login.home.starts_with(UNSURE) {
        return Err(unsure());
    }
    if let Some(proxy) = crate::proxy::blocked() {
        bail!("{}", tf!("代理 {proxy} 尚未就绪", proxy = proxy.as_str()));
    }
    let count = || {
        refresh(native, &login, &source.command, None);
        let cache = lock(cache());
        match cache.get(&login) {
            Some(Entry {
                read, failed: None, ..
            }) => Ok((read.as_ref()).map_or(0, |(_, read)| read.more.resets_left.unwrap_or(0))),
            entry => bail!("{}", entry.map_or(String::new(), Entry::error)),
        }
    };
    let consume = |id: &str| native.quota_reset(source.program, &source.command, id);
    spend(&login, ask.left, count, consume)
}

/// 一次没等到结果的使用：可能已经用掉了。
struct Loose {
    /// 交上去的编号：再用时照原样给，不会用掉两张
    id: String,
    /// 那时还有几张
    left: u32,
}

/// 各登录的重置卡：正在用的、没等到结果的。
#[derive(Default)]
struct Cards {
    going: Vec<Login>,
    loose: HashMap<Login, Loose>,
}

fn cards() -> &'static Mutex<Cards> {
    static CARDS: OnceLock<Mutex<Cards>> = OnceLock::new();
    CARDS.get_or_init(Mutex::default)
}

/// 用掉一张。用掉了不能退，所以：同一个登录同时只用一次；先用 `count` 现读还有几张，和人确认时看到的 `left` 对不上
/// 就不用；`consume` 没等到结果的，再读一遍看少没少，看不出的说不确定，下次照原来的编号再交。
fn spend(
    login: &Login,
    left: u32,
    count: impl Fn() -> Result<u32>,
    consume: impl Fn(&str) -> Result<Reset>,
) -> Result<Reset> {
    struct Going<'a>(&'a Login);
    impl Drop for Going<'_> {
        fn drop(&mut self) {
            lock(cards()).going.retain(|login| login != self.0);
        }
    }
    {
        let mut cards = lock(cards());
        if cards.going.contains(login) {
            bail!("{}", tr("正在使用重置卡，请稍候"));
        }
        cards.going.push(login.clone());
    }
    let _going = Going(login);
    if count()? != left {
        return Ok(Reset {
            done: false,
            note: tr("重置卡的数量已变化，请核对后重试").to_string(),
        });
    }
    let kept = lock(cards()).loose.remove(login);
    // 比那时少了：那一次用掉了，这是新的一次
    let id = match kept.filter(|kept| kept.left == left) {
        Some(kept) => kept.id,
        None => crate::native::runners::uuid()?,
    };
    let done = consume(&id);
    let now = count();
    let err = match done {
        Ok(reset) => return Ok(reset),
        Err(err) => err,
    };
    if now.is_ok_and(|now| now < left) {
        return Ok(Reset {
            done: true,
            note: String::new(),
        });
    }
    (lock(cards()).loose).insert(login.clone(), Loose { id, left });
    bail!(
        "{}",
        tf!("无法确认重置卡是否已使用：{err}", err = format!("{err:#}"))
    )
}

/// 每一队里的都做一遍：各队一起做，一队里同时最多做 `most` 个。
fn each<T: Send>(
    queues: impl Iterator<Item = Vec<T>>,
    most: usize,
    work: impl Fn(T) + Send + Sync,
) {
    std::thread::scope(|scope| {
        for queue in queues {
            let workers = queue.len().min(most);
            let queue = Arc::new(Mutex::new(queue.into_iter()));
            for _ in 0..workers {
                let (queue, work) = (queue.clone(), &work);
                scope.spawn(move || {
                    loop {
                        let Some(one) = lock(&queue).next() else {
                            return;
                        };
                        work(one);
                    }
                });
            }
        }
    });
}

fn unsure() -> anyhow::Error {
    anyhow!(tr(
        "无法读取预设的 --settings（相对路径请改为绝对路径），无法确定 Claude Code 的配置目录"
    ))
}

/// 去读一个登录的额度，记下来。别的请求刚读过的（等锁时，照间隔 `every` 算）不再读；None 是一定读。
fn refresh(native: &Native, login: &Login, command: &str, every: Option<u32>) {
    let guard = probe_lock(login);
    let _held = lock(&guard);
    if every.is_some_and(|every| !due(login, now(), every)) {
        return;
    }
    let result = match login.home.starts_with(UNSURE) {
        true => Err(unsure()),
        false => probe(native, login.program, command),
    };
    let now = now();
    let mut cache = lock(cache());
    let entry = cache.entry(login.clone()).or_default();
    entry.tried = now;
    match result {
        Ok(read) => {
            entry.read = Some((now, read));
            entry.failed = None;
            entry.fails = 0;
        }
        Err(err) => {
            let reason = format!("{err:#}");
            entry.fails = entry.fails.saturating_add(1);
            // 原因变了才记：没装的程序每次问都失败，日志会越积越多
            if entry.error() != reason {
                let who = match login.home.is_empty() {
                    true => format!("{:?}", login.program),
                    false => format!("{:?} {}", login.program, login.home),
                };
                crate::daemon::log(&format!("Quota query failed for {who}: {reason}"));
            }
            entry.failed = Some(err);
        }
    }
}

/// 问一次。设了代理、还没就绪的不问（问也是失败），留着上次的、写明原因。
fn probe(native: &Native, program: Program, command: &str) -> Result<Read> {
    if let Some(proxy) = crate::proxy::blocked() {
        bail!("{}", tf!("代理 {proxy} 尚未就绪", proxy = proxy.as_str()));
    }
    if let Some(asked) = native.quota(program, command) {
        return asked;
    }
    match program.quota {
        Some(Kind::Claude | Kind::Codex) | None => bail!("{}", tr("无法读取额度")),
        Some(Kind::Agy) => {
            let output = crate::programs::ask(program, command, "usage --json", AGY_WAIT)?;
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
    let mut missed: Vec<Account> = Vec::new();
    for (login, command, names) in logins {
        let Some(entry) = cache.get(login) else {
            continue;
        };
        let Some((at, read)) = &entry.read else {
            if let Some((first, rest)) = names.split_first() {
                missed.push(Account {
                    program: login.program,
                    name: first.clone(),
                    also: rest.to_vec(),
                    homes: vec![login.home.clone()],
                    error: entry.error(),
                    ..Default::default()
                });
            }
            continue;
        };
        let key = match read.identity.is_empty() {
            true => format!("{:?}/{}", login.program, login.home),
            false => format!("{:?}#{}", login.program, read.identity),
        };
        let from = names.first().map(|name| Source {
            name: name.clone(),
            program: login.program,
            command: command.clone(),
        });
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
            if !account.homes.contains(&login.home) {
                account.homes.push(login.home.clone());
            }
            if *at > account.read {
                account.plan = read.plan.clone();
                account.windows = windows;
                account.more = read.more.clone();
                account.resets_from = from;
                account.read = *at;
                account.error = entry.error();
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
                homes: vec![login.home.clone()],
                plan: read.plan.clone(),
                windows,
                more: read.more.clone(),
                resets_from: from,
                read: *at,
                error: entry.error(),
            },
        ));
    }
    Quota {
        accounts: accounts.into_iter().map(|(_, account)| account).collect(),
        missed,
        now: 0,
    }
}

/// 百分数 → 0～100 的整数（往上取：99.3 算 100，和 Claude Code 自己显示的一样）。
fn percent(used: f64) -> u8 {
    used.ceil().clamp(0., 100.) as u8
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
        ..Read::default()
    })
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod tests;
