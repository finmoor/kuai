use std::collections::HashMap;

use fr_core::program::Program;
use fr_core::quota::Window;
use serde_json::json;

use super::*;

/// Claude Code 2.1.337 的 `get_usage`（只留用到的字段）。
fn claude_usage() -> Value {
    json!({
        "subscription_type": "max",
        "rate_limits_available": true,
        "rate_limits": {
            "five_hour": { "utilization": 27, "resets_at": "2026-12-05T20:09:59.774321+00:00" },
            "seven_day": { "utilization": 64, "resets_at": "2026-12-07T10:59:59.774343+00:00" },
            "extra_usage": { "is_enabled": false },
            "limits": [
                { "kind": "session", "group": "session", "percent": 27, "percent_precise": 26.1,
                  "resets_at": "2026-12-05T20:09:59.774321+00:00", "scope": null },
                { "kind": "weekly_all", "group": "weekly", "percent": 64, "percent_precise": 63.6,
                  "resets_at": "2026-12-07T10:59:59.774343+00:00", "scope": null },
                { "kind": "weekly_scoped", "group": "weekly", "percent": 100, "percent_precise": 99.3,
                  "resets_at": "2026-12-07T10:59:59.774506+00:00",
                  "scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null } },
            ],
        },
    })
}

fn claude_init() -> Value {
    json!({
        "stored_login_organization_uuid": "org-1",
        "account": { "subscriptionType": "Claude Max" },
    })
}

#[test]
fn claude_各档和订阅() {
    let read = claude_read(&claude_init(), &claude_usage()).unwrap();
    assert_eq!(read.identity, "org-1");
    assert_eq!(read.plan, "Max");
    assert_eq!(read.extra_usage, Some(false));
    let spans: Vec<(&str, &str, u8, u32)> = read
        .windows
        .iter()
        .map(|w| (w.span.as_str(), w.scope.as_str(), w.used, w.minutes))
        .collect();
    assert_eq!(
        spans,
        [
            ("5h", "", 27, 300),
            ("7d", "", 64, 10_080),
            ("7d", "Fable", 100, 10_080)
        ]
    );
    // 2026-12-05T20:09:59Z
    assert_eq!(read.windows[0].resets, Some(1_796_501_399));
}

#[test]
fn claude_旧的写法和读不到() {
    let mut usage = claude_usage();
    usage["rate_limits"]
        .as_object_mut()
        .unwrap()
        .remove("limits");
    let read = claude_read(&json!({}), &usage).unwrap();
    let spans: Vec<(&str, u8)> = read
        .windows
        .iter()
        .map(|w| (w.span.as_str(), w.used))
        .collect();
    assert_eq!(spans, [("5h", 27), ("7d", 64)]);
    assert_eq!(read.identity, "");
    // API 密钥登录：没有额度
    let none = json!({ "rate_limits_available": false, "rate_limits": null });
    assert!(claude_read(&claude_init(), &none).is_err());
}

#[test]
fn codex_各档和重置次数() {
    let account = json!({ "account": { "type": "chatgpt", "email": "a@b", "planType": "pro" } });
    let limits = json!({
        "rateLimits": {
            "primary": { "usedPercent": 72, "windowDurationMins": 10080, "resetsAt": 1_796_887_723u64 },
            "secondary": null,
            "planType": "pro",
        },
        "rateLimitResetCredits": { "availableCount": 2 },
    });
    let read = codex_read(&account, &limits).unwrap();
    assert_eq!(read.plan, "Pro");
    assert_eq!(read.resets_left, Some(2));
    assert_eq!(read.identity, "a@b");
    assert_eq!(
        read.windows,
        [Window {
            span: "7d".into(),
            scope: String::new(),
            used: 72,
            resets: Some(1_796_887_723),
            minutes: 10_080,
        }]
    );
    // 没登录
    assert!(codex_read(&json!({ "account": null }), &limits).is_err());
    // 没写长度：前一个 5 小时、后一个每周
    let bare = json!({ "primary": { "usedPercent": 5 }, "secondary": { "usedPercent": 40 } });
    let spans: Vec<(String, u32)> = codex_windows(&bare)
        .into_iter()
        .map(|w| (w.span, w.minutes))
        .collect();
    assert_eq!(spans, [("5h".to_string(), 300), ("7d".to_string(), 10_080)]);
}

#[test]
fn agy_一组和几组() {
    let one = json!({
        "status": "SUCCESS",
        "command": { "data": { "groups": [{
            "name": "Gemini Models",
            "buckets": [
                { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.48174145817756653,
                  "reset_time": "2026-12-09T00:16:01Z" },
                { "id": "gemini-5h", "window": "5h", "remaining_fraction": 1, "reset_time": "2026-12-05T21:21:42Z" },
            ],
        }] } },
    });
    let read = agy_read(&one).unwrap();
    assert_eq!(read.plan, "Gemini");
    let spans: Vec<(&str, &str, u8)> = read
        .windows
        .iter()
        .map(|w| (w.span.as_str(), w.scope.as_str(), w.used))
        .collect();
    assert_eq!(spans, [("7d", "", 52), ("5h", "", 0)]);

    let mut two = one.clone();
    two["command"]["data"]["groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "name": "Claude Models", "buckets": [
            { "window": "5h", "remaining_fraction": 0.5, "reset_time": "2026-12-05T21:21:42Z" },
        ] }));
    let read = agy_read(&two).unwrap();
    assert_eq!(read.plan, "");
    let scopes: Vec<&str> = read.windows.iter().map(|w| w.scope.as_str()).collect();
    assert_eq!(scopes, ["Gemini", "Gemini", "Claude"]);

    let failed = json!({ "status": "ERROR", "response": "Not signed in\n" });
    assert_eq!(agy_read(&failed).unwrap_err().to_string(), "Not signed in");
}

#[test]
fn 订阅的写法() {
    assert_eq!(plan_name("max"), "Max");
    assert_eq!(plan_name("Claude Max"), "Max");
    assert_eq!(plan_name("pro"), "Pro");
    assert_eq!(plan_name(""), "");
}

fn login(program: Program, home: &str) -> Login {
    Login {
        program,
        home: home.to_string(),
    }
}

fn entry(identity: &str, used: u8, error: &str) -> Entry {
    Entry {
        read: Some((
            100,
            Read {
                identity: identity.to_string(),
                plan: "Max".to_string(),
                windows: vec![Window {
                    span: "5h".into(),
                    used,
                    ..Default::default()
                }],
                ..Read::default()
            },
        )),
        error: error.to_string(),
        tried: 100,
    }
}

#[test]
fn 同一个订阅合成一项() {
    let a = login(Program::CLAUDE, "");
    let b = login(Program::CLAUDE, "~/.claude-b");
    let c = login(Program::CLAUDE, "~/.claude-c");
    let x = login(Program::CODEX, "");
    let none = login(Program::AGY, "");
    let logins = vec![
        (
            a.clone(),
            "claude".to_string(),
            vec!["Claude Code".to_string()],
        ),
        (b.clone(), "b".to_string(), vec!["Claude B".to_string()]),
        (
            c.clone(),
            "c".to_string(),
            vec!["Claude C".to_string(), "Claude C2".to_string()],
        ),
        (x.clone(), "codex".to_string(), vec!["Codex".to_string()]),
        (
            none.clone(),
            "agy".to_string(),
            vec!["Antigravity CLI".to_string()],
        ),
    ];
    let mut cache = HashMap::new();
    cache.insert(a, entry("org-1", 10, ""));
    // 和第一个同一个组织：合进去，名字记在 also
    cache.insert(b, entry("org-1", 10, ""));
    cache.insert(c, entry("org-2", 50, "无法连接"));
    cache.insert(x, entry("", 72, ""));
    // 没读到过的（没装、没登录）不列
    cache.insert(
        none,
        Entry {
            read: None,
            error: "x".into(),
            tried: 1,
        },
    );
    let quota = merged(&logins, &cache);
    let names: Vec<(&str, Vec<&str>)> = quota
        .accounts
        .iter()
        .map(|a| (a.name.as_str(), a.also.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(
        names,
        [
            ("Claude Code", vec!["Claude B"]),
            ("Claude C", vec!["Claude C2"]),
            ("Codex", vec![]),
        ]
    );
    assert_eq!(quota.accounts[1].error, "无法连接");
    assert_eq!(quota.accounts[1].read, 100);
    assert_eq!(quota.accounts[2].program, Program::CODEX);
}

#[test]
fn 短的档在前() {
    let window = |span: &str, scope: &str, minutes: u32| Window {
        span: span.into(),
        scope: scope.into(),
        minutes,
        ..Default::default()
    };
    let mut first = entry("", 1, "");
    if let Some((_, read)) = &mut first.read {
        // agy 先给每周、再给 5 小时；Claude Code 分模型的跟在不分的后面
        read.windows = vec![
            window("7d", "Fable", 10080),
            window("7d", "", 10080),
            window("5h", "", 300),
        ];
    }
    let a = login(Program::AGY, "");
    let logins = vec![(
        a.clone(),
        "agy".to_string(),
        vec!["Antigravity CLI".to_string()],
    )];
    let cache = HashMap::from([(a, first)]);
    let quota = merged(&logins, &cache);
    let order: Vec<(&str, &str)> = quota.accounts[0]
        .windows
        .iter()
        .map(|w| (w.span.as_str(), w.scope.as_str()))
        .collect();
    assert_eq!(order, [("5h", ""), ("7d", ""), ("7d", "Fable")]);
}

#[test]
fn 相对路径的_settings_算不出登录_各自一组不去读() {
    let relative = "claude --settings work/claude.json";
    let a = Login::of(Program::CLAUDE, relative);
    assert!(a.home.starts_with(UNSURE));
    // 和不带 --settings 的默认登录分开，两条相对路径的也分开
    assert_ne!(a, Login::of(Program::CLAUDE, "claude"));
    assert_ne!(
        a,
        Login::of(Program::CLAUDE, "claude --settings other.json")
    );
    // 写在命令里的 JSON 照读
    let inline = r#"claude --settings '{"env":{"CLAUDE_CONFIG_DIR":"/opt/c"}}'"#;
    assert_eq!(Login::of(Program::CLAUDE, inline).home, "/opt/c");
    refresh(&Native::default(), &a, relative, true);
    let cache = lock(cache());
    let entry = &cache[&a];
    assert!(entry.read.is_none());
    assert!(entry.error.contains("--settings"), "{}", entry.error);
}
