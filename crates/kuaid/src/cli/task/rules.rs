//! `kuai task` 里收场规则的写法、看法。

use std::collections::HashSet;

use anyhow::Result;
use fr_core::i18n::{tr, trc};
use fr_core::protocol::HookState;
use fr_core::rules::{self, Do, On, Quota, Retry, Rule, Rules};
use fr_core::session_state::reported;
use fr_core::tasks::{Run, TaskFile};
use fr_core::tf;
use serde_json::{Value, json};

use super::super::args::{QuotaArg, TaskFields};
use super::super::client::Client;
use super::super::out::{self, Ctx, Table};
use super::super::session::list_sessions;

/// 没写间隔的，隔这么久重试
const EVERY: u64 = 600;

/// 写了哪几样改哪几样；一样都没写的是 false。
pub fn edit(rules: &mut Rules, fields: &TaskFields) -> Result<bool> {
    let before = rules.clone();
    if let Some(text) = &fields.answer_within {
        rules.wait = span(text)?;
    }
    if let Some(quota) = fields.on_quota {
        rules.quota = match quota {
            QuotaArg::Wait => Quota::Wait,
            QuotaArg::Stop => Quota::Stop,
        };
    }
    if let Some(times) = fields.retry {
        let every = rules.retry.map_or(EVERY, |retry| retry.every);
        rules.retry = (times > 0).then_some(Retry { times, every });
    }
    if let Some(text) = &fields.retry_every {
        let every = span(text)?;
        match &mut rules.retry {
            Some(retry) => retry.every = every,
            None => return Err(out::usage(tr("--retry-every 要和 --retry 一起用"))),
        }
    }
    if let Some(first) = fields.answer.first() {
        let mut answers = match first.starts_with('+') {
            true => std::mem::take(&mut rules.answers),
            false => Vec::new(),
        };
        for text in &fields.answer {
            match text.trim() {
                "-" => answers.clear(),
                text => answers.push(answer(text.strip_prefix('+').unwrap_or(text))?),
            }
        }
        rules.answers = answers;
    }
    rules.check().map_err(out::usage)?;
    Ok(*rules != before)
}

/// 时长；`0`、`-` 是不限、马上。
fn span(text: &str) -> Result<u64> {
    match text.trim() {
        "0" | "-" => Ok(0),
        text => Ok(out::parse_span(text)?.as_secs()),
    }
}

/// `command npm test* = allow`、`edit .env* = deny 不要改它`、`question 是否提交 = 不提交`。
fn answer(text: &str) -> Result<Rule> {
    let bad = || {
        out::usage(tf!(
            "自动回答的写法无效：{text}。示例：\"command npm test* = allow\"",
            text = text
        ))
    };
    let (on, rest) = text
        .trim()
        .split_once(char::is_whitespace)
        .ok_or_else(bad)?;
    let on = (On::ALL.into_iter())
        .find(|one| one.id() == on)
        .ok_or_else(bad)?;
    let (pattern, what) = rest.rsplit_once(" = ").ok_or_else(bad)?;
    let (word, more) = match what.trim().split_once(char::is_whitespace) {
        Some((word, more)) => (word, more.trim()),
        None => (what.trim(), ""),
    };
    let known = (Do::ALL.into_iter()).find(|one| one.id() == word);
    let (r#do, said) = match (on, known) {
        (On::Question, Some(Do::First)) if more.is_empty() => (Do::First, ""),
        (On::Question, _) => (Do::Reply, what.trim()),
        (_, Some(Do::Deny)) => (Do::Deny, more),
        (_, Some(Do::Allow)) if more.is_empty() => (Do::Allow, ""),
        _ => return Err(bad()),
    };
    Ok(Rule {
        on,
        r#match: pattern.trim().to_string(),
        r#do,
        text: said.to_string(),
    })
}

/// `kuai task show` 里的几行；没设的是空的，不显示。
pub fn rows(rules: &Rules) -> [(&'static str, String); 4] {
    [
        (
            tr("等待回答"),
            match rules.wait {
                0 => String::new(),
                wait => tf!("最多 {time}", time = rules::span(wait)),
            },
        ),
        (
            tr("额度用完"),
            match rules.quota {
                Quota::Wait => String::new(),
                Quota::Stop => tr("结束本次运行").to_string(),
            },
        ),
        (
            tr("运行失败"),
            rules.retry.map_or_else(String::new, |retry| {
                tf!(
                    "重试 {n} 次，间隔 {time}",
                    n = retry.times,
                    time = rules::span(retry.every)
                )
            }),
        ),
        (
            tr("自动回答"),
            (rules.answers.iter().enumerate())
                .map(|(ix, rule)| format!("{}. {}", ix + 1, rule.line()))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    ]
}

/// 在等人确认、回答的会话。
pub fn asking(client: &mut Client) -> Result<HashSet<String>> {
    Ok((list_sessions(client)?.into_iter())
        .filter(|info| reported(info.talk.as_ref(), info.hook) == Some(HookState::Asking))
        .map(|info| info.term)
        .collect())
}

/// 在等着什么：额度重置、回答（`asking` 是在等人回答的会话）。`at`：把 1970 年以来的秒数写成时刻。
pub fn waiting(run: &Run, asking: &HashSet<String>, at: impl Fn(u64) -> String) -> Option<String> {
    if let Some(limit) = &run.limit {
        return Some(match limit.resets {
            Some(resets) => tf!("等待额度重置 · {time}", time = at(resets)),
            None => tr("等待额度重置").to_string(),
        });
    }
    if let Some(deadline) = run.deadline {
        return Some(tf!("等待回答 · {time} 前", time = at(deadline)));
    }
    let open = run.ended.is_none() && !run.detached;
    let term = run.term.as_ref().filter(|_| open)?;
    (asking.contains(term)).then(|| tr("等待确认").to_string())
}

/// `kuai task answers <运行>`。
pub fn print_answers(ctx: &Ctx, file: &TaskFile, run: &str) -> Result<()> {
    let found = (file.runs.iter().find(|item| item.id == run))
        .ok_or_else(|| out::not_found(trc("对象", "运行记录"), run))?;
    if ctx.json {
        let items: Vec<Value> = (found.answered.iter())
            .map(|one| {
                let mut value = serde_json::to_value(one).unwrap_or_default();
                out::times(&mut value, &["at"], &[]);
                value
            })
            .collect();
        return out::json(&json!({ "items": items }));
    }
    if found.answered.is_empty() {
        errln!("{}", tr("此运行没有自动回答"));
        return Ok(());
    }
    let mut table = Table::new(&[
        tr("时间"),
        tr("类别"),
        tr("内容"),
        tr("回答"),
        tr("依据的规则"),
    ])
    .cap(2, 64)
    .cap(3, 32)
    .cap(4, 64);
    for one in &found.answered {
        let rules: Vec<String> = one.rules.iter().map(Rule::line).collect();
        table.row(vec![
            match &file.clock {
                Some(clock) => out::wall(clock.wall_at(one.at)),
                None => out::local(one.at),
            },
            one.on.label().into(),
            one.asked.clone(),
            match one.text.is_empty() {
                true => one.r#do.label().into(),
                false => one.text.clone(),
            },
            rules.join(tr("、")),
        ]);
    }
    table.print()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 自动回答的写法() {
        let parsed =
            |text: &str| answer(text).map(|rule| (rule.on, rule.r#match, rule.r#do, rule.text));
        let rule =
            |on, pattern: &str, r#do, text: &str| (on, pattern.to_string(), r#do, text.to_string());
        for (text, wanted) in [
            (
                "command npm test* = allow",
                rule(On::Command, "npm test*", Do::Allow, ""),
            ),
            (
                "command X = 1 make = deny 不用编译",
                rule(On::Command, "X = 1 make", Do::Deny, "不用编译"),
            ),
            ("edit .env* = deny", rule(On::Edit, ".env*", Do::Deny, "")),
            (
                "web docs.example.com = allow",
                rule(On::Web, "docs.example.com", Do::Allow, ""),
            ),
            (
                "question 是否提交 = 不提交",
                rule(On::Question, "是否提交", Do::Reply, "不提交"),
            ),
            ("question * = first", rule(On::Question, "*", Do::First, "")),
            (
                "question 选哪个 = first one",
                rule(On::Question, "选哪个", Do::Reply, "first one"),
            ),
        ] {
            assert_eq!(parsed(text).unwrap(), wanted, "{text}");
        }
        for text in [
            "",
            "command",
            "command npm test*",
            "command npm test* = yes",
            "command npm test* = allow 好",
            "shell npm test* = allow",
        ] {
            assert!(parsed(text).is_err(), "{text}");
        }
    }
}
