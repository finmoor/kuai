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
        failed: (!error.is_empty()).then(|| anyhow!("{error}")),
        tried: 100,
        ..Default::default()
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
            failed: Some(anyhow!("x")),
            tried: 1,
            ..Default::default()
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

/// 用掉不能退：张数对不上、正在用的不交；没等到结果的看少没少，看不出的下次照同一个编号再交。
#[test]
fn 重置卡_点两遍不多用_没等到结果的沿用编号() {
    use std::cell::RefCell;
    let login = login(Program::CODEX, "~/.codex-cards");
    let (left, sent) = (RefCell::new(2u32), RefCell::new(Vec::<String>::new()));
    let count = || Ok(*left.borrow());
    let done = |note: &str| Reset {
        done: note.is_empty(),
        note: note.into(),
    };
    let take = |id: &str| {
        sent.borrow_mut().push(id.to_string());
        *left.borrow_mut() -= 1;
    };

    // 用掉一张；照旧的张数再点一遍不交
    let used = spend(&login, 2, count, |id| {
        take(id);
        let twice = spend(&login, 1, count, |_| panic!("正在用的又交了一次"));
        assert!(twice.unwrap_err().to_string().contains("正在使用重置卡"));
        Ok(done(""))
    });
    assert_eq!(used.unwrap(), done(""));
    let stale = spend(&login, 2, count, |_| panic!("张数对不上还交")).unwrap();
    assert!(
        !stale.done && stale.note.contains("数量已变化"),
        "{stale:?}"
    );

    // 出错了，可是少了一张：用掉了
    *left.borrow_mut() = 5;
    let lost = |id: &str| {
        take(id);
        Err(anyhow!("超时"))
    };
    assert_eq!(spend(&login, 5, count, lost).unwrap(), done(""));

    // 出错了，张数没变：说不确定，下次照同一个编号交；有了结果，再下次是新的编号
    sent.borrow_mut().clear();
    let mute = |id: &str| {
        sent.borrow_mut().push(id.to_string());
        Err(anyhow!("超时"))
    };
    let err = spend(&login, 4, count, mute).unwrap_err().to_string();
    assert!(err.contains("无法确认") && err.contains("超时"), "{err}");
    let ends = |id: &str| {
        sent.borrow_mut().push(id.to_string());
        Ok(done("额度尚未使用，无需重置"))
    };
    assert!(!spend(&login, 4, count, ends).unwrap().done);
    assert!(!spend(&login, 4, count, ends).unwrap().done);
    let ids = sent.borrow().clone();
    assert!(ids[0] == ids[1] && ids[1] != ids[2], "{ids:?}");

    // 没等到结果的那次后来生效了（张数少了）：再用是新的一次
    sent.borrow_mut().clear();
    spend(&login, 4, count, mute).unwrap_err();
    *left.borrow_mut() = 3;
    spend(&login, 3, count, ends).unwrap();
    let ids = sent.borrow().clone();
    assert_ne!(ids[0], ids[1]);

    // 额度读不出：不交
    let blind = || bail!("未登录");
    let err = spend(&login, 3, blind, |_| panic!("没读到张数还交")).unwrap_err();
    assert_eq!(err.to_string(), "未登录");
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
    refresh(&Native::default(), &a, relative, None);
    let cache = lock(cache());
    let entry = &cache[&a];
    assert!(entry.read.is_none());
    assert!(entry.error().contains("--settings"), "{}", entry.error());
}

#[test]
fn 存着的失败原因照看的人的语言写() {
    use fr_core::i18n::{Lang, Phrase, scoped, tr};
    let _zh = scoped(Some(Lang::Zh));
    let entry = Entry {
        failed: Some(Phrase(|| tr("程序未响应")).into()),
        ..Default::default()
    };
    assert_eq!(entry.error(), "程序未响应");
    let _en = scoped(Some(Lang::En));
    assert_eq!(entry.error(), tr("程序未响应"));
    assert!(entry.error().is_ascii(), "{}", entry.error());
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
            tried: now(),
            ..Default::default()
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

#[test]
fn 隔多久再查_失败的越等越久_不超过设的间隔() {
    let entry = |fails| Entry {
        fails,
        ..Entry::default()
    };
    assert_eq!(entry(0).wait(5), 300);
    assert_eq!(entry(0).wait(30), 1800);
    let waits: Vec<u64> = (1..=6).map(|fails| entry(fails).wait(15)).collect();
    assert_eq!(waits, [60, 120, 240, 480, 900, 900]);
    assert_eq!(entry(u32::MAX).wait(15), 900);
}

#[test]
fn 关了的不查_也不回存着的() {
    let ask = QuotaAsk {
        sources: vec![Source {
            name: "Claude Code".into(),
            program: Program::CLAUDE,
            command: "claude".into(),
        }],
        refresh: false,
    };
    let quota = get(&Native::default(), &ask, None);
    assert!(quota.accounts.is_empty() && quota.missed.is_empty());
    assert!(quota.now > 0);
}
