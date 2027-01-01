//! 定时任务的说法：时间怎么写、多久以后、用了多久、各个选项叫什么。桌面端的任务页和命令行共用。

use crate::i18n::{self, tr, trc};
use crate::program::Program;
use crate::schedule::{Schedule, Time, Wall};
use crate::task::{Confirm, Launch};
use crate::tasks::{Missed, Overlap};
use crate::tf;

/// 星期几的简称：0 是周日。
pub fn weekday(day: u32) -> &'static str {
    match day % 7 {
        0 => tr("周日"),
        1 => tr("周一"),
        2 => tr("周二"),
        3 => tr("周三"),
        4 => tr("周四"),
        5 => tr("周五"),
        _ => tr("周六"),
    }
}

/// 「每周」后面那几天里的一天：中文只写「一」「三」，英文写 Mon、Wed。
fn weekday_bare(day: u32) -> &'static str {
    match day % 7 {
        0 => trc("星期", "日"),
        1 => trc("星期", "一"),
        2 => trc("星期", "二"),
        3 => trc("星期", "三"),
        4 => trc("星期", "四"),
        5 => trc("星期", "五"),
        _ => trc("星期", "六"),
    }
}

/// 每周的几天，周一在前、周日在最后。
pub fn sorted_days(days: &[u32]) -> Vec<u32> {
    let mut days: Vec<u32> = days.iter().map(|day| day % 7).collect();
    days.sort_by_key(|day| (*day + 6) % 7);
    days.dedup();
    days
}

/// 什么时候运行，一句话：「工作日 02:00」「每周一、三、五 09:00」「表达式 0 8-20 * * 1-5」。
pub fn schedule(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Once { date, time } => {
            tf!(
                "仅一次 {date} {time}",
                date = date.to_string(),
                time = time.to_string()
            )
        }
        Schedule::Hourly => tr("每小时").to_string(),
        Schedule::Daily { time } => tf!("每天 {time}", time = time.to_string()),
        Schedule::Weekdays { time } => tf!("工作日 {time}", time = time.to_string()),
        Schedule::Weekly { days, time } => {
            let days: Vec<&str> = sorted_days(days).into_iter().map(weekday_bare).collect();
            tf!(
                "每周{days} {time}",
                days = days.join(trc("星期", "、")),
                time = time.to_string()
            )
        }
        Schedule::Cron { expr } => tf!("表达式 {expr}", expr = expr.trim()),
        Schedule::Manual => tr("手动").to_string(),
    }
}

/// 任务什么时候运行：按时间的写时间；挂着触发器的（`event`）写「事件触发」，两样都有的都写。
pub fn runs(schedule: &Schedule, event: bool) -> String {
    match (schedule, event) {
        (schedule, false) => self::schedule(schedule),
        (Schedule::Manual, true) => tr("事件触发").to_string(),
        (schedule, true) => {
            format!("{}{}{}", self::schedule(schedule), tr("，"), tr("事件触发"))
        }
    }
}

fn day_number(at: &Wall) -> i64 {
    at.minutes().div_euclid(1440)
}

fn clock(at: &Wall) -> String {
    Time::new(at.hour, at.minute).to_string()
}

/// 某一刻相对现在怎么写：「今天 13:00」「明天 02:00」「周一 02:00」（七天之内的）、「昨天 02:00」，
/// 再远的「11-25 02:00」，不是今年的带年份。
pub fn when(at: &Wall, now: &Wall) -> String {
    let days = day_number(at) - day_number(now);
    let time = clock(at);
    match days {
        0 => tf!("今天 {time}", time),
        1 => tf!("明天 {time}", time),
        -1 => tf!("昨天 {time}", time),
        2..=6 => format!("{} {time}", weekday(at.weekday())),
        _ if at.year == now.year => format!("{:02}-{:02} {time}", at.month, at.day),
        _ => format!("{:04}-{:02}-{:02} {time}", at.year, at.month, at.day),
    }
}

/// 短的开始时间，同一个任务的几次运行在会话页里靠它区分：当天的「14:46」，别的日子「11-26 14:46」，
/// 不是今年的带上年份。不知道主机现在几点时只写时分。
pub fn short_when(at: &Wall, now: Option<&Wall>) -> String {
    let time = clock(at);
    match now {
        Some(now) if day_number(at) != day_number(now) => match at.year == now.year {
            true => format!("{:02}-{:02} {time}", at.month, at.day),
            false => format!("{:04}-{:02}-{:02} {time}", at.year, at.month, at.day),
        },
        _ => time,
    }
}

/// 那一刻是哪天：今天的空着，昨天写「昨天」，更早「12-28」，半年以前的才带年份（跨年不算）。按我的时区。
fn past_day(at: i64, now: i64) -> (String, String) {
    let mine = crate::zone::mine();
    let (at, now) = (mine.wall_at(at), mine.wall_at(now));
    let day = match day_number(&now) - day_number(&at) {
        ..=0 => String::new(),
        1 => tr("昨天").to_string(),
        2..=182 => format!("{:02}-{:02}", at.month, at.day),
        _ => format!("{:04}-{:02}-{:02}", at.year, at.month, at.day),
    };
    (day, clock(&at))
}

/// 会话那一行里最后的时间：今天「14:32」，昨天「昨天」，更早「12-28」，半年以前「2026-05-28」。都是 1970 年
/// 以来的秒数，按我的时区写。
pub fn row_when(at: i64, now: i64) -> String {
    match past_day(at, now) {
        (day, time) if day.is_empty() => time,
        (day, _) => day,
    }
}

/// 对话里的一刻：同上，不是今天的后面还有几点（「昨天 21:09」「12-28 16:40」）。
pub fn said_when(at: i64, now: i64) -> String {
    match past_day(at, now) {
        (day, time) if day.is_empty() => time,
        (day, time) => format!("{day} {time}"),
    }
}

/// 离那一刻还有多久：「46 分钟后」「21 小时后」「3 天后」（隔了几天按日子算，不按 24 小时）。
pub fn until(at: &Wall, now: &Wall) -> String {
    left(at.minutes() - now.minutes(), days(at, now))
}

/// 隔了几天，按日子算。
pub fn days(at: &Wall, now: &Wall) -> i64 {
    day_number(at) - day_number(now)
}

/// 同 [`until`]：还有多少分钟，按日子算隔了几天。
pub fn left(minutes: i64, days: i64) -> String {
    if minutes < 1 {
        return tr("即将运行").to_string();
    }
    if minutes < 60 {
        return tf!("{n} 分钟后", n = minutes);
    }
    if minutes < 24 * 60 || days < 1 {
        return tf!("{n} 小时后", n = minutes / 60);
    }
    tf!("{n} 天后", n = days.max(1))
}

/// 用了多久：「40 秒」「26 分 00 秒」「1 小时 05 分」「1 天 4 小时」。
pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => tf!("{s} 秒", s = seconds),
        60..3600 => tf!(
            "{m} 分 {s} 秒",
            m = seconds / 60,
            s = format!("{:02}", seconds % 60)
        ),
        3600..86400 => tf!(
            "{h} 小时 {m} 分",
            h = seconds / 3600,
            m = format!("{:02}", seconds % 3600 / 60)
        ),
        _ => tf!(
            "{d} 天 {h} 小时",
            d = seconds / 86400,
            h = seconds % 86400 / 3600
        ),
    }
}

/// 常驻进程运行了多久：「5 分钟」「2 小时 10 分钟」「3 天 2 小时」。
pub fn uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds % 86400 / 3600, seconds % 3600 / 60);
    match (days, hours) {
        (0, 0) => tf!("{n} 分钟", n = minutes),
        (0, _) => tf!("{h} 小时 {m} 分钟", h = hours, m = minutes),
        _ => tf!("{d} 天 {h} 小时", d = days, h = hours),
    }
}

/// 没选仓库的任务运行的目录，给人看的写法（`~/.kuai/tasks/<dir>`）。
pub fn task_dir(dir: &str) -> String {
    format!("~/.kuai/tasks/{dir}")
}

/// 多久以前（`seconds` 是 1970 年以来的秒数，`now` 同）：刚刚、5 分钟前、3 小时前、2 天前。
pub fn ago(seconds: u64, now: u64) -> String {
    let passed = now.saturating_sub(seconds);
    match passed {
        0..60 => tr("刚刚").to_string(),
        60..3600 => tf!("{n} 分钟前", n = passed / 60),
        3600..86400 => tf!("{n} 小时前", n = passed / 3600),
        _ => tf!("{n} 天前", n = passed / 86400),
    }
}

/// 句子里主机名两边的空格（「在 {host} 上」）按代入的名字定（界面文案规范「标点」）：名字的头、尾是
/// 汉字（「本机」、起的中文名）时，挨着汉字的那一边不留空格。
pub fn fit_host(text: String, host: &str) -> String {
    let (Some(first), Some(last)) = (host.chars().next(), host.chars().last()) else {
        return text;
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(host) {
        let before = &rest[..at];
        out.push_str(match before.strip_suffix(' ') {
            Some(kept) if is_han(first) && kept.chars().last().is_some_and(is_han) => kept,
            _ => before,
        });
        out.push_str(host);
        let after = &rest[at + host.len()..];
        rest = match after.strip_prefix(' ') {
            Some(kept) if is_han(last) && kept.chars().next().is_some_and(is_han) => kept,
            _ => after,
        };
    }
    out.push_str(rest);
    out
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

/// 思考深度的说法；空着是「默认」。
pub fn effort(effort: &str) -> String {
    match effort {
        "" => tr("默认").to_string(),
        "low" => trc("思考深度", "低").to_string(),
        "medium" => trc("思考深度", "中").to_string(),
        "high" => trc("思考深度", "高").to_string(),
        "xhigh" => trc("思考深度", "超高").to_string(),
        "max" => trc("思考深度", "最高").to_string(),
        other => other.to_string(),
    }
}

/// Claude Code 内置的别名（2.1.333 的程序里读到的，它没有列模型的命令）：(别名, 说明, 组名)。
pub fn claude_aliases() -> [(&'static str, &'static str, &'static str); 9] {
    let (latest, long) = (tr("最新版别名"), tr("100 万上下文"));
    [
        ("fable", "Fable", latest),
        ("opus", "Opus", latest),
        ("sonnet", "Sonnet", latest),
        ("haiku", "Haiku", latest),
        ("best", tr("能用的最强模型"), latest),
        ("opusplan", tr("Opus 规划，Sonnet 执行"), latest),
        ("fable[1m]", "Fable", long),
        ("opus[1m]", "Opus", long),
        ("sonnet[1m]", "Sonnet", long),
    ]
}

/// 模型列表是怎么读来的（写在列表底下）：运行的命令 `<程序> models`、问它的插件。
pub fn models_command(source: Option<crate::program::Models>, program: &str) -> String {
    match source {
        Some(crate::program::Models::Plugin) => tr("由插件提供").to_string(),
        _ => format!("{program} models"),
    }
}

/// 对话会话的思考深度写成字（程序报的编号；空的是默认）。
pub fn effort_label(level: &str) -> String {
    match level {
        "" | "auto" | "default" => trc("思考深度", "默认").to_string(),
        "none" | "off" => tr("不思考").to_string(),
        "minimal" => tr("最低").to_string(),
        "ultra" => trc("思考深度", "极致").to_string(),
        other => effort(other),
    }
}

/// 「将运行」命令后面那个小牌：提示词前面要跟的参数（Antigravity CLI 的 `-i`、OpenCode 的
/// `--prompt`）也写出来，免得以为命令后面直接跟提示词。
pub fn prompt_chip(launch: &Launch) -> String {
    match launch.prompt_flag.is_empty() {
        true => tr("提示词").to_string(),
        false => format!("{} {}", launch.prompt_flag, tr("提示词")),
    }
}

/// 「需要确认时」的几种。
pub fn confirm(confirm: Confirm) -> &'static str {
    match confirm {
        Confirm::Default => tr("按程序设置"),
        Confirm::ReadOnly => tr("只读"),
        Confirm::AcceptEdits => tr("自动接受文件修改"),
        Confirm::Auto => tr("自动处理"),
        Confirm::SkipAll => tr("全部跳过"),
    }
}

/// 「需要确认时」选项下面的说明：程序表里这家做法不一样的照表（[`crate::program::Args::confirm_notes`]）。
/// `root`：任务所在主机的常驻进程以 root 运行（有的程序这时不许「全部跳过」）。
pub fn confirm_tip(program: Option<Program>, confirm: Confirm, root: bool) -> String {
    let args = program.and_then(|program| program.spec().term.args.as_ref());
    if let (Some(program), Some(args)) = (program, args) {
        if confirm == Confirm::SkipAll && root && args.no_root_skip {
            return tf!(
                "{program} 以 root 运行时不能跳过全部确认，保存时改为「按程序设置」。",
                program = program.name
            );
        }
        let index = Confirm::CHOICES
            .iter()
            .position(|choice| *choice == confirm);
        if let Some(note) = index.and_then(|index| args.confirm_notes[index]) {
            return tr(note).to_string();
        }
    }
    match confirm {
        Confirm::Default => tr("沿用程序设置；需要确认时等待响应。"),
        Confirm::ReadOnly => tr("不修改文件，不运行会造成改动的命令。"),
        Confirm::AcceptEdits => tr("修改仓库内的文件无需确认，其他命令仍需确认。"),
        Confirm::Auto => tr("程序自动判断是否需要确认。"),
        Confirm::SkipAll => tr("不经确认执行任何命令。仅在隔离环境中使用。"),
    }
    .to_string()
}

pub fn missed(missed: Missed) -> &'static str {
    match missed {
        Missed::CatchUp => tr("主机恢复后补运行最近一次"),
        Missed::Skip => tr("跳过"),
    }
}

pub fn overlap(overlap: Overlap) -> &'static str {
    match overlap {
        Overlap::Skip => tr("跳过本次"),
        Overlap::Run => tr("照常运行"),
    }
}

/// 保留几次会话：0 是全部。
pub fn keep(keep: u32) -> String {
    match keep {
        0 => tr("全部").to_string(),
        n => tf!("最近 {n} 次", n),
    }
}

/// kuaid 写进运行记录的原因、说明、步骤的名字（中文）换成界面语言：几句的一句句换，`步骤名：原因` 的两半分开
/// 换。程序自己说的原样。
pub fn reason(text: &str) -> String {
    let half = |text: &str| {
        let (name, why) = text.split_once('：').filter(|_| !text.contains('；'))?;
        let (en_name, en_why) = (i18n::restate(name), i18n::restate(why));
        if en_name.is_none() && en_why.is_none() {
            return None;
        }
        let name = en_name.unwrap_or_else(|| name.to_string());
        let why = en_why.unwrap_or_else(|| why.to_string());
        Some(format!("{name}{}{why}", tr("：")))
    };
    let one = |text: &str| i18n::restate(text).or_else(|| half(text));
    if let Some(said) = one(text) {
        return said;
    }
    // 接在一起时，前面几句末尾的句号去掉了
    let ended = |part: &str| Some(one(&format!("{part}。"))?.trim_end_matches('.').to_string());
    let parts = (text.split('；')).map(|part| one(part).or_else(|| ended(part)).ok_or(part));
    let parts: Vec<Result<String, &str>> = parts.collect();
    if parts.iter().all(Result::is_err) {
        return text.to_string();
    }
    let parts: Vec<String> = (parts.into_iter())
        .map(|part| part.unwrap_or_else(str::to_string))
        .collect();
    parts.join(tr("；"))
}

#[cfg(test)]
mod tests {
    use super::{
        duration, fit_host, reason, row_when, said_when, schedule, sorted_days, until, uptime, when,
    };
    use crate::schedule::{Date, Schedule, Time, Wall};

    #[test]
    fn 会话和对话里的时间_跨零点跨年_半年以前才带年份() {
        use crate::i18n::{Lang, scoped};
        let (_zh, _mine) = (scoped(Some(Lang::Zh)), crate::zone::scoped("Asia/Shanghai"));
        // 2027-01-01 00:10 上海
        let now = 1_798_733_400;
        let said = |ago: i64| (row_when(now - ago, now), said_when(now - ago, now));
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(said(60), two("00:09", "00:09"));
        assert_eq!(said(-120), two("00:12", "00:12"), "主机的钟快一点");
        assert_eq!(said(20 * 60), two("昨天", "昨天 23:50"));
        assert_eq!(said(3 * 86400), two("12-29", "12-29 00:10"));
        assert_eq!(said(182 * 86400), two("07-03", "07-03 00:10"));
        assert_eq!(
            said(200 * 86400),
            two("2026-06-15", "2026-06-15 00:10"),
            "半年以前"
        );
    }

    #[test]
    fn 常驻进程写的原因照界面语言写() {
        use crate::i18n::{Lang, scoped};
        let text = "提交：退出码 2；工作树中有 3 个被 Git 忽略的文件，已保留；AI 说的话";
        let _zh = scoped(Some(Lang::Zh));
        assert_eq!(reason(text), text);
        let _en = scoped(Some(Lang::En));
        assert_eq!(reason("上一次仍在运行"), "Previous run still running");
        let said = reason(text).to_lowercase();
        assert!(
            said.contains("exit code 2; ") && said.contains("3 "),
            "{said}"
        );
        assert!(said.ends_with("; ai 说的话"), "{said}");
        // 接在前面的，末尾的句号去掉了
        let said = reason("未找到程序配置，无法信任运行目录。运行时可能需要确认；已取消");
        assert!(said.is_ascii() && said.contains("; "), "{said}");
        // 变量里是中文的跟着换：`3 秒`
        let said = reason("等待确认超过 3 秒");
        assert!(said.is_ascii() && said.contains("3 s"), "{said}");
        // 程序自己说的、认不出的原样
        for text in ["3 个用例没过", "npm ERR! missing script", ""] {
            assert_eq!(reason(text), text);
        }
    }

    #[test]
    fn 主机名两边的空格按名字定() {
        let fit = |text: &str, host: &str| fit_host(text.to_string(), host);
        assert_eq!(
            fit("正在读取 本机 上的模型…", "本机"),
            "正在读取本机上的模型…"
        );
        assert_eq!(fit("本机 上 Codex 记下的", "本机"), "本机上 Codex 记下的");
        assert_eq!(
            fit("在 本机 的 ~/.kuai/tasks/本机巡检 中运行", "本机"),
            "在本机的 ~/.kuai/tasks/本机巡检 中运行"
        );
        assert_eq!(
            fit("正在读取 build-01 上的模型…", "build-01"),
            "正在读取 build-01 上的模型…"
        );
        // 头是汉字、尾是字母的：只去掉前面的
        assert_eq!(
            fit("在 构建机 ci 上运行", "构建机 ci"),
            "在构建机 ci 上运行"
        );
        assert_eq!(
            fit("Loading models on Local…", "Local"),
            "Loading models on Local…"
        );
        assert_eq!(fit("没有主机", ""), "没有主机");
    }

    #[test]
    fn 时间按今天明天星期几写() {
        // 2026-11-27 是周五
        let now = Wall::new(2026, 11, 27, 12, 14);
        assert_eq!(when(&Wall::new(2026, 11, 27, 13, 0), &now), "今天 13:00");
        assert_eq!(when(&Wall::new(2026, 11, 28, 2, 0), &now), "明天 02:00");
        assert_eq!(when(&Wall::new(2026, 11, 30, 2, 0), &now), "周一 02:00");
        assert_eq!(when(&Wall::new(2026, 11, 26, 2, 0), &now), "昨天 02:00");
        assert_eq!(when(&Wall::new(2026, 11, 25, 2, 0), &now), "11-25 02:00");
        assert_eq!(when(&Wall::new(2027, 1, 2, 8, 0), &now), "2027-01-02 08:00");
    }

    #[test]
    fn 多久以后() {
        let now = Wall::new(2026, 11, 27, 12, 14);
        assert_eq!(until(&Wall::new(2026, 11, 27, 13, 0), &now), "46 分钟后");
        assert_eq!(until(&Wall::new(2026, 11, 28, 9, 0), &now), "20 小时后");
        // 周五中午到周一凌晨：按日子算是 3 天
        assert_eq!(until(&Wall::new(2026, 11, 30, 2, 0), &now), "3 天后");
    }

    #[test]
    fn 用了多久_运行了多久() {
        assert_eq!(duration(40), "40 秒");
        assert_eq!(duration(26 * 60), "26 分 00 秒");
        assert_eq!(duration(3600 + 5 * 60), "1 小时 05 分");
        assert_eq!(duration(28 * 3600 + 120), "1 天 4 小时");
        assert_eq!(uptime(5 * 60), "5 分钟");
        assert_eq!(uptime(2 * 3600 + 600), "2 小时 10 分钟");
        assert_eq!(uptime(3 * 86400 + 2 * 3600), "3 天 2 小时");
    }

    #[test]
    fn 时间的一句话() {
        let at = Time::new(9, 0);
        assert_eq!(schedule(&Schedule::Daily { time: at }), "每天 09:00");
        assert_eq!(schedule(&Schedule::Weekdays { time: at }), "工作日 09:00");
        assert_eq!(
            schedule(&Schedule::Weekly {
                days: vec![5, 1, 3],
                time: at
            }),
            "每周一、三、五 09:00"
        );
        assert_eq!(
            schedule(&Schedule::Once {
                date: Date::new(2026, 11, 28),
                time: at
            }),
            "仅一次 2026-11-28 09:00"
        );
        assert_eq!(sorted_days(&[0, 6, 1]), vec![1, 6, 0]);
    }
}
