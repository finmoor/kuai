//! 订阅额度：会话页左栏底部列出窗口那台主机上登录的各个订阅用了
//! 多少（程序表里写了怎么查额度的，[`crate::program::Spec::quota`]）。
//!
//! 客户端把这台主机上这几个程序的预设（名字和命令）交给 kuaid（`quota.get`，参数 [`QuotaAsk`]），
//! kuaid 按预设命令运行时的环境分出各个登录（同一个程序、同一个配置目录是同一个登录），逐个去问程序，
//! 存 5 分钟；同一个订阅的几个登录（Claude Code 按组织、Codex 按账号认）合成一项。开着的对话会话每轮
//! 结束时顺带更新。都不花额度。账号的邮箱、组织不发给客户端。

use serde::{Deserialize, Serialize};

use crate::program::Program;

/// 程序表里写了怎么查额度的（[`crate::program::Spec::quota`]）：命令运行的是它就能查。
pub fn of(command: &str) -> Option<Program> {
    Program::of_command(command).filter(|program| program.quota.is_some())
}

/// 能查额度的预设（[`of`]），按排的先后；隐藏了的不算。
pub fn sources(presets: &[crate::preset::Preset]) -> Vec<Source> {
    (presets.iter())
        .filter(|preset| preset.shown)
        .filter_map(|preset| {
            let program = of(&preset.run())?;
            Some(Source {
                name: preset.name.clone(),
                program,
                command: preset.run(),
            })
        })
        .collect()
}

/// 一档叫什么：「5 小时」「本周」「本周（Fable）」。
pub fn window_label(window: &Window) -> String {
    let span = match window.span.as_str() {
        "5h" => crate::i18n::tr("5 小时").to_string(),
        "7d" => crate::i18n::tr("本周").to_string(),
        "1d" => crate::i18n::tr("今天").to_string(),
        other => other.to_string(),
    };
    match window.scope.is_empty() {
        true => span,
        false => crate::tf!("{span}（{scope}）", span, scope = &window.scope),
    }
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
        (account.windows.iter())
            .filter(|window| !short || window.minutes < 1440)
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

/// `quota.get` 的回答：一个订阅一项，按预设的先后。没装、没登录的不列。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub accounts: Vec<Account>,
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
    /// 订阅（Max、Pro）；Antigravity CLI 是模型组（Gemini）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<Window>,
    /// Claude Code 的额外用量开没开（快速模式要用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<bool>,
    /// Codex 可用的重置次数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_left: Option<u32>,
    /// 上面这些是什么时候读到的（1970 年以来的秒数）
    #[serde(default)]
    pub read: u64,
    /// 最近一次读失败的原因；上面还是之前读到的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// 一档额度（5 小时、每周……）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// 多长：`5h`、`7d`、`1d`（别的按分钟数写成 `90m` 这样）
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
