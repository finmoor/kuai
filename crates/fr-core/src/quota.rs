//! 订阅额度：会话页左栏底部列出窗口那台主机上登录的各个订阅用了
//! 多少（查得了额度的各家程序，[`Program::metered`]）。
//!
//! 客户端把这台主机上这几个程序的预设（名字和命令）交给 kuaid（`quota.get`，参数 [`QuotaAsk`]），
//! kuaid 按预设命令运行时的环境分出各个登录（同一个程序、同一个配置目录是同一个登录），逐个去问程序，
//! 存 5 分钟；同一个订阅的几个登录（Claude Code 按组织、Codex 按账号认）合成一项。开着的对话会话每轮
//! 结束时顺带更新。都不花额度。账号的邮箱、组织不发给客户端。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::program::Program;

/// 命令运行的那家程序，主机 `host`（它的标识）上查得了额度的（[`Program::metered`]）。
pub fn of(host: &str, command: &str) -> Option<Program> {
    Program::of_command(command).filter(|program| program.metered(host))
}

/// 主机 `host` 上能查额度的预设（[`of`]），按排的先后；隐藏了的不算。
pub fn sources(host: &str, presets: &[crate::preset::Preset]) -> Vec<Source> {
    (presets.iter())
        .filter(|preset| preset.shown)
        .filter_map(|preset| {
            let program = of(host, &preset.run())?;
            Some(Source {
                name: preset.name.clone(),
                program,
                command: preset.run(),
            })
        })
        .collect()
}

/// 一档叫什么：「5 小时」「本周」「本月」「本周（Fable）」。
pub fn window_label(window: &Window) -> String {
    let span = span_label(window);
    match window.scope.is_empty() {
        true => span,
        false => crate::tf!("{span}（{scope}）", span, scope = &window.scope),
    }
}

/// 同 [`window_label`]，不写是哪些模型的。
fn span_label(window: &Window) -> String {
    match window.span.as_str() {
        "5h" => crate::i18n::tr("5 小时").to_string(),
        "7d" => crate::i18n::tr("本周").to_string(),
        "30d" => crate::i18n::tr("本月").to_string(),
        "1d" => crate::i18n::tr("今天").to_string(),
        other => other.to_string(),
    }
}

/// 一档画在双圈的哪一圈。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ring {
    /// 不到一天的
    Outer,
    /// 每周的
    Inner,
}

/// 明细里的一行：一档。
#[derive(Debug, Clone, PartialEq)]
pub struct Row<'a> {
    /// 前面先写一行小标题：从这一行起是只算哪组模型的；没有的是空的
    pub head: &'a str,
    pub label: String,
    /// 不在圈里的是 None：每天、每月的，另有不分模型的一档时只算某个模型的
    pub ring: Option<Ring>,
    pub window: &'a Window,
}

/// 明细里各档怎么排，各端一样：只算某组模型的有几档时（Antigravity CLI）放在一起、上面写组名，每行还是「5 小时」
/// 「本周」；只有一档的写在名称里（「本周（Fable）」）。
pub fn rows(account: &Account) -> Vec<Row<'_>> {
    let windows = &account.windows;
    let of = |scope: &str| windows.iter().filter(|one| one.scope == scope).count();
    let grouped = |window: &Window| !window.scope.is_empty() && of(&window.scope) > 1;
    let mut out: Vec<Row> = (windows.iter())
        .filter(|window| !grouped(window))
        .map(|window| Row {
            head: "",
            label: window_label(window),
            ring: ring_of(account, window),
            window,
        })
        .collect();
    let mut seen: Vec<&str> = Vec::new();
    for first in windows.iter().filter(|window| grouped(window)) {
        if seen.contains(&first.scope.as_str()) {
            continue;
        }
        seen.push(&first.scope);
        let own = windows.iter().filter(|window| window.scope == first.scope);
        out.extend(own.enumerate().map(|(nth, window)| Row {
            head: if nth == 0 { &first.scope } else { "" },
            label: span_label(window),
            ring: ring_of(account, window),
            window,
        }));
    }
    out
}

/// 一档画在哪一圈：和 [`span_used`] 算进去的是同一批。
fn ring_of(account: &Account, window: &Window) -> Option<Ring> {
    let ring = |window: &Window| match window.minutes {
        WEEK => Some(Ring::Inner),
        ..1440 => Some(Ring::Outer),
        _ => None,
    };
    let own = ring(window)?;
    let plain = |other: &Window| other.scope.is_empty() && ring(other) == Some(own);
    (window.scope.is_empty() || !account.windows.iter().any(plain)).then_some(own)
}

/// 每周一档的长度（分钟）。
const WEEK: u32 = 7 * 1440;

/// 短的一档（`long` 为假：5 小时这样不到一天的）或每周一档（`long` 为真）已用多少，同类有几档取
/// 最高的。每天、每月这样的只在详情里列，不算进「本周」。只算某个模型的（本周（Fable））不算，只在
/// 详情里列；同类全是分模型的（Antigravity CLI 有几组模型时）才算它们。
pub fn span_used(account: &Account, long: bool) -> Option<u8> {
    let same = |window: &&Window| match long {
        true => window.minutes == WEEK,
        false => window.minutes < 1440,
    };
    let plain = (account.windows.iter())
        .filter(same)
        .filter(|window| window.scope.is_empty())
        .map(|window| window.used)
        .max();
    plain.or_else(|| account.windows.iter().filter(same).map(|w| w.used).max())
}

/// 一个订阅一行写的数：本周的，没有每周一档时是短的，都没有的（只有每天一档这样的）取各档最高的。
pub fn headline(account: &Account) -> u8 {
    span_used(account, true)
        .or_else(|| span_used(account, false))
        .or_else(|| account.windows.iter().map(|window| window.used).max())
        .unwrap_or(0)
}

/// [`headline`] 写的数是哪一档的：「本周」；没有每周一档的是用得最多的那一档的名字。
pub fn headline_label(account: &Account) -> String {
    let most = |short: bool| {
        let kind = |window: &&Window| !short || window.minutes < 1440;
        // 和 [`span_used`] 一样：有不分模型的只在它们里挑
        let plain = (account.windows.iter()).any(|window| kind(&window) && window.scope.is_empty());
        (account.windows.iter())
            .filter(kind)
            .filter(|window| !(short && plain) || window.scope.is_empty())
            .max_by_key(|window| window.used)
            .map(window_label)
            .unwrap_or_default()
    };
    match (span_used(account, true), span_used(account, false)) {
        (Some(_), _) => crate::i18n::tr("本周").to_string(),
        (None, Some(_)) => most(true),
        (None, None) => most(false),
    }
}

/// 一个会话里和额度有关的：运行的哪家程序、用的哪个登录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Using {
    pub program: Program,
    /// 运行中的程序实际用的配置目录（[`crate::agent::Brief::home`]）；不知道（休眠了、没连着对话）是 None
    pub home: Option<String>,
    /// 开它的预设的名字；不是预设开的是空的
    pub preset: String,
}

impl Using {
    /// 主机 `host` 上列表里的会话 `info` 的。
    pub fn of_info(host: &str, info: &crate::protocol::TermInfo) -> Option<Using> {
        use crate::session_state::{Kind, kind_of_info};
        let program = match (&info.slept, kind_of_info(info)) {
            (Some(slept), _) => Program::by_bin(&slept.program),
            (None, Kind::Agent(program)) => Some(program),
            _ => None,
        };
        Using::of(host, info.talk.as_ref(), program, info.start.as_ref())
    }

    /// 会话的额度记在哪：`talk` 是连着的对话，`program` 是没连着时知道的程序，`start` 是开它的预设。
    /// 不是 AI 程序的、这台主机上查不了这家程序的额度的是 None。
    pub fn of(
        host: &str,
        talk: Option<&crate::agent::Brief>,
        program: Option<Program>,
        start: Option<&crate::protocol::SessionStart>,
    ) -> Option<Using> {
        let program = (talk.map(|talk| talk.agent)).or(program)?;
        program.metered(host).then(|| Using {
            program,
            home: talk.and_then(|talk| talk.home.clone()),
            // 开着别的程序的预设（在它开的终端里换了程序）不算
            preset: (start.filter(|start| of(host, &start.command) == Some(program)))
                .map(|start| start.name.clone())
                .unwrap_or_default(),
        })
    }
}

/// `accounts` 里登录在配置目录 `home` 的那个。
fn at_home(accounts: &[Account], using: &Using, home: &str) -> Option<usize> {
    (accounts.iter())
        .position(|one| one.program == using.program && one.homes.iter().any(|dir| dir == home))
}

/// `accounts` 里叫开这个会话的预设的名字的那个。
fn by_preset(accounts: &[Account], using: &Using) -> Option<usize> {
    let named = |one: &Account| one.name == using.preset || one.also.contains(&using.preset);
    (accounts.iter())
        .position(|one| !using.preset.is_empty() && one.program == using.program && named(one))
}

/// 会话用的是哪个订阅（第几个）：先照配置目录，再照开它的预设，再是程序默认的登录；都对不上的用这家
/// 程序的第一个。这家程序一个订阅都没有的是 None。
pub fn account_of(accounts: &[Account], using: &Using) -> Option<usize> {
    (using.home.as_deref())
        .and_then(|home| at_home(accounts, using, home))
        .or_else(|| by_preset(accounts, using))
        .or_else(|| at_home(accounts, using, ""))
        .or_else(|| (accounts.iter()).position(|one| one.program == using.program))
}

/// 额度收起时写的那一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// [`Quota::accounts`] 里的第几个
    Read(usize),
    /// 没有数的：名字和没读到的原因（[`Account::error`]）
    Missed(Account),
}

/// 收起时那一行写哪个（`read`、`missed` 是 [`Quota`] 的两组）：看着的会话用的那个订阅；还没看过用额度的
/// 会话（`using` 是 None）是第一个。没读到它的额度时写它自己的名字和原因，不拿别的订阅的数顶。
pub fn line(read: &[Account], missed: &[Account], using: Option<&Using>) -> Line {
    let Some(using) = using else {
        return Line::Read(0);
    };
    let pick = |find: &dyn Fn(&[Account]) -> Option<usize>| {
        (find(read).map(Line::Read))
            .or_else(|| find(missed).map(|at| Line::Missed(missed[at].clone())))
    };
    let known = (using.home.as_deref())
        .and_then(|home| pick(&|accounts| at_home(accounts, using, home)))
        .or_else(|| pick(&|accounts| by_preset(accounts, using)));
    // 知道它的配置目录、对不上哪个预设的：读的那几个里没有它，不猜
    let guess = || match using.home {
        Some(_) => None,
        None => pick(&|accounts| account_of(accounts, using)),
    };
    known.or_else(guess).unwrap_or_else(|| {
        Line::Missed(Account {
            program: using.program,
            name: match using.preset.is_empty() {
                true => using.program.spec().name.to_string(),
                false => using.preset.clone(),
            },
            error: tr("只读取已显示的预设的额度").to_string(),
            ..Default::default()
        })
    })
}

/// 已用到这么多算快用完（界面上变黄）。
pub const HIGH: u8 = 75;

/// `quota.get` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaAsk {
    /// 这台主机上这几个程序的预设，按排的先后
    pub sources: Vec<Source>,
    /// 不用存着的，都重新读
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

/// 一个预设。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub program: Program,
    /// 预设的命令（看它前面设的环境变量、`--settings` 里的环境变量）
    pub command: String,
}

/// `quota.get` 的回答：一个订阅一项，按预设的先后。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub accounts: Vec<Account>,
    /// 从没读到过的登录（没装、没登录、一直连不上）：不列，看着用它的会话时写在收起的那一行（[`line`]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<Account>,
    /// kuaid 回答时的时刻（1970 年以来的秒数）：客户端拿它减 [`Account::read`] 算多久以前读的，
    /// 两边的钟对不上也不差
    #[serde(default)]
    pub now: u64,
}

/// 一个订阅。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub program: Program,
    /// 第一个用它的预设的名字
    pub name: String,
    /// 合进来的别的预设的名字（同一个订阅）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// 登录着它的配置目录（主目录下的写成 `~/…`，程序默认的是空串）：认会话用的是哪个订阅
    /// （[`account_of`]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub homes: Vec<String>,
    /// 订阅（Max、Pro）；Antigravity CLI 是模型组（Gemini）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<Window>,
    #[serde(flatten)]
    pub more: More,
    /// 重置卡在 Kuai 里能直接用时：[`Self::more`] 是照哪个预设的登录读的，用的就是它的卡
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_from: Option<Source>,
    /// 上面这些是什么时候读到的（1970 年以来的秒数）
    #[serde(default)]
    pub read: u64,
    /// 最近一次读失败的原因；上面还是之前读到的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// 各档以外的：额外用量、重置卡。[`Account`] 和插件的回答里都平铺着写；不知道的不写。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct More {
    /// 用完以后能不能接着用、另外计费（Claude Code 的快速模式也要开着它）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<bool>,
    /// 额外用量还剩多少，写好的（`15,765`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_left: String,
    /// 额外用量用了多少，写好的，有上限的带上限（`$3.20 / $50.00`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_spent: String,
    /// 有几张重置卡（用掉一张，各档马上重置）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_left: Option<u32>,
    /// 最早到期的那张什么时候到期（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_until: Option<u64>,
    /// 重置卡在会话里发什么命令用（`/limit-reset`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resets_command: String,
}

impl More {
    /// 「额外用量」一行写什么；没有这回事的是 None。
    pub fn extra(&self) -> Option<String> {
        match (self.extra_usage, &self.extra_left, &self.extra_spent) {
            (Some(false), _, _) => Some(tr("未开启").to_string()),
            (_, left, _) if !left.is_empty() => Some(crate::tf!("剩余 {n}", n = left)),
            (_, _, spent) if !spent.is_empty() => Some(crate::tf!("已用 {n}", n = spent)),
            (Some(true), _, _) => Some(tr("已开启").to_string()),
            (None, _, _) => None,
        }
    }

    /// 有重置卡、要在会话里用的：发什么命令。
    pub fn resets_hint(&self) -> Option<String> {
        (self.resets_left.unwrap_or(0) > 0 && !self.resets_command.is_empty()).then(|| {
            crate::tf!(
                "在会话中发送 {command} 使用",
                command = &self.resets_command
            )
        })
    }
}

impl Account {
    /// 重置卡在 Kuai 里能用时，用之前确认的那段话。
    pub fn reset_ask(&self) -> Option<String> {
        let left = self.reset()?.left;
        Some(crate::tf!(
            "{name} 的额度将立即重置，之后剩余 {n} 张。此操作无法撤销。",
            name = &self.name,
            n = left - 1
        ))
    }

    /// 用一张重置卡时交给 kuaid 的；没有卡、不能在 Kuai 里用的是 None。
    pub fn reset(&self) -> Option<ResetAsk> {
        let left = self.more.resets_left.filter(|left| *left > 0)?;
        let source = self.resets_from.clone()?;
        Some(ResetAsk { source, left })
    }
}

/// `quota.reset` 的参数：用掉 `source` 这个登录的一张重置卡。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetAsk {
    #[serde(flatten)]
    pub source: Source,
    /// 确认时看到的还有几张。和现在的对不上（别处刚用过、点了两遍）就不用
    pub left: u32,
}

/// `quota.reset` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reset {
    /// 真的重置了；没有（各档还没用、没有卡了）时 [`Self::note`] 是原因
    pub done: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// 一档额度（5 小时、每周……）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// 多长：`5h`、`7d`、`30d`（一个月）、`1d`（别的按分钟数写成 `90m` 这样）
    pub span: String,
    /// 只算某个模型、某组模型的：模型或组的名字（Fable、Gemini）；空的是全部
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// 用了百分之多少
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<u64>,
    /// 一档多少分钟（算匀速用到此刻应在哪）；0 是不知道
    #[serde(default)]
    pub minutes: u32,
}

impl Window {
    /// 这一档的时间过了多少（0～1）：匀速用到此刻应用掉的份额。不知道长度、重置时刻的是 None。
    pub fn elapsed(&self, now: u64) -> Option<f32> {
        let resets = self.resets?;
        if self.minutes == 0 {
            return None;
        }
        let total = u64::from(self.minutes) * 60;
        let left = resets.saturating_sub(now).min(total);
        Some(1. - left as f32 / total as f32)
    }
}

/// 数按千分位写：`15765.79` → `15,765`。`decimals` 是留几位小数（舍去后面的，不进位）。
pub fn grouped(value: f64, decimals: u32) -> String {
    let scale = 10f64.powi(decimals as i32);
    // 先往上一点点：1.15 * 100 存成 114.999…
    let units = (value.abs() * scale + 1e-6).floor();
    let text = format!("{:.*}", decimals as usize, units / scale);
    let (whole, part) = match text.split_once('.') {
        Some((whole, part)) => (whole, format!(".{part}")),
        None => (text.as_str(), String::new()),
    };
    let mut out = String::new();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    match value < 0. && units > 0. {
        true => format!("-{out}{part}"),
        false => out + &part,
    }
}

/// 金额：`$3.20`、`€3.20`，别的货币写成 `3.20 SEK`。
pub fn money(value: f64, currency: &str, decimals: u32) -> String {
    let number = grouped(value, decimals);
    match currency.to_ascii_uppercase().as_str() {
        "" | "USD" => format!("${number}"),
        "EUR" => format!("€{number}"),
        "GBP" => format!("£{number}"),
        other => format!("{number} {other}"),
    }
}

/// 分钟数 → [`Window::span`] 的写法。
pub fn span_of(minutes: u64) -> String {
    match minutes {
        m if m > 0 && m % 1440 == 0 => format!("{}d", m / 1440),
        m if m > 0 && m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

/// RFC 3339 的时刻（`2026-12-05T20:10:00.143754+00:00`、`2026-12-09T00:16:01Z`）→ 1970 年以来的秒数。
/// 小数秒舍去；认不出的是 None。
pub fn parse_time(text: &str) -> Option<u64> {
    parse_time_ms(text).map(|ms| ms / 1000)
}

/// 同 [`parse_time`]，到毫秒。
pub fn parse_time_ms(text: &str) -> Option<u64> {
    let text = text.trim();
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let sep = |at: usize, chars: &[u8]| text.as_bytes().get(at).is_some_and(|b| chars.contains(b));
    if !(sep(4, b"-") && sep(7, b"-") && sep(10, b"Tt ") && sep(13, b":") && sep(16, b":")) {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    // 小数秒，再是时区
    let mut rest = text.get(19..)?;
    let mut millis = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        let head = format!("{:0<3}", &frac[..digits.min(3)]);
        millis = head.parse::<i64>().unwrap_or(0);
        rest = &frac[digits..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hours: i64 = rest.get(1..3)?.parse().ok()?;
            let minutes: i64 = rest.get(4..6)?.parse().ok()?;
            if rest.len() != 6 || rest.as_bytes()[3] != b':' {
                return None;
            }
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let days = crate::schedule::days_from_civil(year as i32, month as u32, day as u32);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(secs * 1000 + millis).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只算某组模型的几档放在一起_每行写得和别家一样() {
        let window = |span: &str, scope: &str, minutes: u32| Window {
            span: span.into(),
            scope: scope.into(),
            minutes,
            ..Window::default()
        };
        let shown = |windows: Vec<Window>| -> Vec<(String, String, Option<Ring>)> {
            let account = Account {
                windows,
                ..Account::default()
            };
            (rows(&account).into_iter())
                .map(|row| (row.head.to_string(), row.label, row.ring))
                .collect()
        };
        let row = |head: &str, label: &str, ring| (head.to_string(), label.to_string(), ring);
        let agy = shown(vec![
            window("5h", "Gemini", 300),
            window("5h", "Claude", 300),
            window("7d", "Gemini", WEEK),
            window("7d", "Claude", WEEK),
        ]);
        let want = [
            row("Gemini", "5 小时", Some(Ring::Outer)),
            row("", "本周", Some(Ring::Inner)),
            row("Claude", "5 小时", Some(Ring::Outer)),
            row("", "本周", Some(Ring::Inner)),
        ];
        assert_eq!(agy, want);
        // 只有一档的写在名称里；每月的不在圈里
        let claude = shown(vec![
            window("5h", "", 300),
            window("7d", "Fable", WEEK),
            window("7d", "", WEEK),
            window("30d", "", 43_200),
        ]);
        let want = [
            row("", "5 小时", Some(Ring::Outer)),
            row("", "本周（Fable）", None),
            row("", "本周", Some(Ring::Inner)),
            row("", "本月", None),
        ];
        assert_eq!(claude, want);
    }

    #[test]
    fn 额外用量_重置卡_怎么写() {
        assert_eq!(grouped(15765.789713, 0), "15,765");
        assert_eq!(grouped(999., 0), "999");
        assert_eq!(grouped(1234567.891, 2), "1,234,567.89");
        assert_eq!(grouped(1.15, 2), "1.15");
        assert_eq!(money(3.2, "USD", 2), "$3.20");
        assert_eq!(money(1200., "JPY", 0), "1,200 JPY");
        let more = |usage: Option<bool>, left: &str, spent: &str| More {
            extra_usage: usage,
            extra_left: left.to_string(),
            extra_spent: spent.to_string(),
            ..More::default()
        };
        assert_eq!(more(None, "", "").extra(), None);
        assert_eq!(more(None, "15,765", "").extra().unwrap(), "剩余 15,765");
        assert_eq!(more(Some(true), "", "").extra().unwrap(), "已开启");
        let spent = more(Some(true), "", "$3.20 / $50.00");
        assert_eq!(spent.extra().unwrap(), "已用 $3.20 / $50.00");
        // 关掉了的不写用了多少
        assert_eq!(more(Some(false), "", "$3.20").extra().unwrap(), "未开启");
        // 没有卡、能直接用的不写怎么用
        let card = |left: u32, command: &str| More {
            resets_left: Some(left),
            resets_command: command.to_string(),
            ..More::default()
        };
        assert_eq!(card(0, "/limit-reset").resets_hint(), None);
        assert_eq!(card(1, "").resets_hint(), None);
        assert!(
            card(1, "/limit-reset")
                .resets_hint()
                .unwrap()
                .contains("/limit-reset")
        );
    }

    #[test]
    fn 一行写本周的_不算分模型的档() {
        let window = |minutes: u32, scope: &str, used: u8| Window {
            minutes,
            scope: scope.into(),
            used,
            ..Default::default()
        };
        let account = |windows: Vec<Window>| Account {
            windows,
            ..Default::default()
        };
        let claude = account(vec![
            window(300, "", 0),
            window(10_080, "", 67),
            window(10_080, "Fable", 100),
        ]);
        assert_eq!(span_used(&claude, false), Some(0));
        assert_eq!(span_used(&claude, true), Some(67));
        assert_eq!(headline(&claude), 67);
        let agy = account(vec![window(300, "Gemini", 40), window(300, "Claude", 90)]);
        assert_eq!(span_used(&agy, false), Some(90));
        assert_eq!(span_used(&agy, true), None);
        assert_eq!(headline(&agy), 90);
        assert_eq!(headline(&account(Vec::new())), 0);
        // 每天一档不算进「本周」，也不顶掉每周一档
        let daily = account(vec![
            window(300, "", 10),
            window(1440, "", 95),
            window(10_080, "", 40),
        ]);
        assert_eq!(span_used(&daily, false), Some(10));
        assert_eq!(span_used(&daily, true), Some(40));
        assert_eq!(headline(&daily), 40);
        let only_daily = account(vec![window(1440, "", 95)]);
        assert_eq!(span_used(&only_daily, true), None);
        assert_eq!(headline(&only_daily), 95);
    }

    #[test]
    fn 收起的一行写看着的会话用的订阅_没读到的写它自己() {
        let account = |name: &str, home: &str, error: &str| Account {
            program: Program::CLAUDE,
            name: name.into(),
            homes: vec![home.into()],
            error: error.into(),
            ..Default::default()
        };
        let read = [
            account("Claude Code", "", ""),
            account("Claude B", "~/.b", ""),
        ];
        let missed = [account("Claude C", "~/.c", "未登录")];
        let show = |program: Program, home: Option<&str>, preset: &str| {
            let using = Using {
                program,
                home: home.map(str::to_string),
                preset: preset.into(),
            };
            match line(&read, &missed, Some(&using)) {
                Line::Read(at) => read[at].name.clone(),
                Line::Missed(one) => format!("{}：{}", one.name, one.error),
            }
        };
        assert_eq!(line(&read, &missed, None), Line::Read(0));
        // 照配置目录，和开它的预设叫什么没关系
        assert_eq!(
            show(Program::CLAUDE, Some("~/.b"), "Claude Code"),
            "Claude B"
        );
        // 还不知道配置目录：照预设的名字，再是默认的登录
        assert_eq!(show(Program::CLAUDE, None, "Claude B"), "Claude B");
        assert_eq!(show(Program::CLAUDE, None, ""), "Claude Code");
        // 从没读到过的、哪个预设都对不上的、一个订阅都没有的程序：写它自己，不写别的订阅的数
        assert_eq!(show(Program::CLAUDE, Some("~/.c"), ""), "Claude C：未登录");
        assert_eq!(show(Program::CLAUDE, None, "Claude C"), "Claude C：未登录");
        let unread = "只读取已显示的预设的额度";
        assert_eq!(
            show(Program::CLAUDE, Some("~/.d"), ""),
            format!("Claude Code：{unread}")
        );
        assert_eq!(
            show(Program::CODEX, None, "审查"),
            format!("审查：{unread}")
        );
    }

    #[test]
    fn 有插件查得了额度的程序_只在那台主机上算() {
        let presets = crate::preset::resolved("", &crate::store::Store::default());
        let asked = |host: &str| -> Vec<Program> {
            (sources(host, &presets).into_iter())
                .map(|source| source.program)
                .collect()
        };
        assert!(!asked("host-a").contains(&Program::OPENCODE));
        crate::program::hosted(
            "host-a",
            &crate::program::Hosted {
                quotas: vec!["opencode".into()],
                ..Default::default()
            },
        );
        assert!(asked("host-a").contains(&Program::OPENCODE));
        assert!(!asked("host-b").contains(&Program::OPENCODE));
        assert!(asked("host-b").contains(&Program::CLAUDE));
        let using = |host: &str| Using::of(host, None, Some(Program::OPENCODE), None);
        assert!(using("host-a").is_some() && using("host-b").is_none());
        // 只有每月一档的：一行写的就是它
        let account = Account {
            windows: vec![Window {
                span: "30d".into(),
                used: 41,
                minutes: 31 * 1440,
                ..Window::default()
            }],
            ..Account::default()
        };
        assert_eq!(
            (headline(&account), headline_label(&account)),
            (41, "本月".to_string())
        );
    }

    #[test]
    fn 时刻() {
        // 2026-12-05T20:10:00Z
        assert_eq!(
            parse_time("2026-12-05T20:10:00.143754+00:00"),
            Some(1_796_501_400)
        );
        assert_eq!(parse_time("2026-12-05T20:10:00Z"), Some(1_796_501_400));
        assert_eq!(parse_time("2026-12-06T04:10:00+08:00"), Some(1_796_501_400));
        assert_eq!(parse_time("2026-12-05T15:10:00-05:00"), Some(1_796_501_400));
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_time_ms("2026-12-05T20:10:00.143754+00:00"),
            Some(1_796_501_400_143)
        );
        assert_eq!(
            parse_time_ms("2026-12-05T20:10:00.5Z"),
            Some(1_796_501_400_500)
        );
        for bad in [
            "",
            "2026-12-05",
            "2026-12-05T20:10:00",
            "2026-13-05T20:10:00Z",
            "x",
        ] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn 档的长度() {
        assert_eq!(span_of(300), "5h");
        assert_eq!(span_of(10_080), "7d");
        assert_eq!(span_of(1440), "1d");
        assert_eq!(span_of(90), "90m");
    }

    #[test]
    fn 时间过了多少() {
        let week = Window {
            span: "7d".into(),
            used: 64,
            resets: Some(1_000_000),
            minutes: 10_080,
            ..Default::default()
        };
        // 还剩一天：过了 6/7
        let now = 1_000_000 - 86_400;
        assert!((week.elapsed(now).unwrap() - 6. / 7.).abs() < 1e-4);
        // 重置时刻过了：整档都过了；比一整档还远的按一整档算
        assert_eq!(week.elapsed(1_000_001), Some(1.));
        assert_eq!(week.elapsed(0), Some(0.));
        let unknown = Window {
            minutes: 0,
            ..week.clone()
        };
        assert_eq!(unknown.elapsed(now), None);
    }
}
