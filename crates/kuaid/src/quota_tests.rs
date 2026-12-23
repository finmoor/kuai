use std::collections::HashMap;

use fr_core::program::Program;
use fr_core::quota::Window;
use serde_json::json;

use super::*;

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
    // 没读到过的（没装、没登录）另放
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
    let missed: Vec<(&str, &str)> = (quota.missed.iter())
        .map(|one| (one.name.as_str(), one.error.as_str()))
        .collect();
    assert_eq!(missed, [("Antigravity CLI", "x")]);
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

#[test]
fn 对话里的各项用量照存着的额度_过了重置时刻的不算() {
    let who = login(Program::CODEX, "/tmp/limits-test");
    assert!(limits(&who).is_empty(), "没读过的是空的");
    let window = |span: &str, scope: &str, used: u8, resets: Option<u64>| Window {
        span: span.into(),
        scope: scope.into(),
        used,
        resets,
        ..Default::default()
    };
    let later = now() + 3600;
    lock(cache()).insert(
        who.clone(),
        Entry {
            read: Some((
                now(),
                Read {
                    windows: vec![
                        window("5h", "", 80, Some(later)),
                        window("7d", "Fable", 91, None),
                        window("7d", "", 99, Some(1)),
                    ],
                    ..Read::default()
                },
            )),
            error: String::new(),
            tried: now(),
        },
    );
    let got: Vec<(String, u8, Option<u64>)> = (limits(&who).into_iter())
        .map(|limit| (limit.name, limit.used, limit.resets))
        .collect();
    assert_eq!(
        got,
        [
            ("5h".to_string(), 80, Some(later)),
            ("7d_Fable".to_string(), 91, None)
        ]
    );
}

#[test]
fn 几队一起问_一队里同时最多问两个_都问到() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let now = [AtomicUsize::new(0), AtomicUsize::new(0)];
    let (most, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let both = AtomicUsize::new(0);
    let queues = vec![vec![0; 5], vec![1; 3]];
    each(queues.into_iter(), 2, |queue: usize| {
        let here = now[queue].fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(here, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(40));
        if now.iter().all(|one| one.load(Ordering::SeqCst) > 0) {
            both.store(1, Ordering::SeqCst);
        }
        now[queue].fetch_sub(1, Ordering::SeqCst);
        done.fetch_add(1, Ordering::SeqCst);
    });
    let count = |one: &AtomicUsize| one.load(Ordering::SeqCst);
    assert_eq!((count(&most), count(&done), count(&both)), (2, 8, 1));
}

#[test]
fn 额度用完时等到哪一刻() {
    let window = |scope: &str, used: u8, resets: Option<u64>| Window {
        span: "5h".into(),
        scope: scope.into(),
        used,
        resets,
        ..Window::default()
    };
    let (all, one) = (window("", 100, Some(10)), window("opus", 100, Some(30)));
    assert_eq!(
        latest(&[all.clone(), window("", 40, Some(20)), one.clone()], 5),
        Some(10)
    );
    let both = [all.clone(), window("", 100, Some(20))];
    assert_eq!(latest(&both, 5), Some(20));
    assert_eq!(latest(&[window("", 40, Some(20)), one], 5), Some(30));
    // 数还没更新
    assert_eq!(
        latest(&[window("", 97, Some(10)), window("", 40, Some(20))], 5),
        Some(10)
    );
    // 已经重置过了：不去等用得最多的那一项
    assert_eq!(
        latest(&[window("", 0, None), window("", 40, Some(20))], 5),
        Some(5)
    );
    assert_eq!(latest(&[window("", 100, None)], 5), None);
    assert_eq!(latest(&[], 5), None);
}
