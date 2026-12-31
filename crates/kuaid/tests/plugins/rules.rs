//! 定时任务的收场规则：自动回答、等人回答的时限、重试、额度用完。程序是假的 Claude Code（kuaid 的
//! `native::fake`，不联网）。

use super::tasks::Work;
use super::*;

/// 装上假的 Claude Code，回启动它的命令。
pub(super) fn claude(home: &Home) -> String {
    let exe = (home.dir.join("fake")).join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(home.dir.join("fake/config")).unwrap();
    std::fs::copy(&home.exe, &exe).unwrap();
    let config = json!({"env": {"CLAUDE_CONFIG_DIR": home.dir.join("fake/config")}});
    let settings = home.write("fake/settings.json", &config.to_string());
    // 信任记在主目录的这一份里
    home.write(".claude.json", "{}");
    format!("{} fake-claude --settings {settings}", exe.display())
}

/// 假的 Claude Code 的额度用满了，`secs` 秒以后重置；回重置的时刻（秒数、写法）。
fn full_until(home: &Home, secs: u64) -> (u64, String) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let resets = now + secs;
    let at = fr_core::schedule::Wall::from_minutes((resets / 60) as i64);
    let stamp = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        at.year,
        at.month,
        at.day,
        at.hour,
        at.minute,
        resets % 60
    );
    home.write(
        "fake/config/usage.json",
        &json!({"rate_limits": {"limits": [
            {"group": "session", "percent": 100, "resets_at": stamp}]}})
        .to_string(),
    );
    (resets, stamp)
}

impl Work {
    /// 假的 Claude Code 被批准、被拒绝了哪些事。
    fn acts(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.home.dir.join("fake/config/acts.log"));
        log.unwrap_or_default().lines().map(String::from).collect()
    }

    fn runs(&self) -> Vec<Value> {
        self.home.json(&["task", "runs"])["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// 预设的命令是脚本，里面自己写着跳过确认：选了「只读」的不把提示词交给它，记成失败；换得过去的换好再交。
#[test]
fn 脚本里写着跳过确认_需要确认时没生效的不运行() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let script = starts::skipping(home, &claude(home));
    let config = home.dir.join("fake/config");
    let add = ["preset", "add", "--name", "脚本", "--program", "claude"];
    let more = ["--home", &*config.to_string_lossy(), "--command", &script];
    home.kuai(&[&add[..], &more[..]].concat());
    let run = |name: &str, confirm: &str| {
        let more = ["--preset", "脚本", "--prompt", "你好", "--confirm", confirm];
        work.add(name, &[&more[..], &["--trust", "yes"]].concat());
        work.start(name)
    };

    let id = run("看一看", "read-only");
    let done = work.done(&id);
    assert_eq!(done["outcome"], "failed", "{done:#}");
    let why = done["reason"].as_str().unwrap();
    assert!(why.contains("「需要确认时」未生效"), "{why}");
    let screen = home.kuai(&["task", "screen", &id]);
    assert!(!screen.contains("你好"), "{screen}");
    let left = home.json(&["session", "list"]);
    assert!(left["items"].as_array().unwrap().is_empty(), "{left}");

    work.answered(&run("改一改", "accept-edits"));
}

#[test]
fn 自动回答_写明的照规则_没写明的等人_逐条记下() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    let prompt = "run: npm test -- --ci && npm run build // edit: docs/a.md // run: rm -rf dist // run: npm run never";
    let rules = [
        "--command",
        &command,
        "--prompt",
        prompt,
        "--answer",
        "command npm * = allow",
        "--answer",
        "command rm * = deny 不要删除",
        "--answer",
        "edit docs/* = allow",
    ];
    work.add("更新", &rules);
    let shown = home.kuai(&["task", "show", "更新"]);
    assert!(shown.contains("2. 运行命令 rm * → 拒绝"), "{shown}");
    let id = work.start("更新");
    // 拒绝以后附的那句话交给它，它接着答完
    let run = work.answered(&id);
    assert_eq!(
        work.acts(),
        [
            "+ npm test -- --ci && npm run build",
            "+ docs/a.md",
            "- rm -rf dist"
        ]
    );
    // 替它信任了运行目录：记在测试自己的主目录里
    let trusted = std::fs::read_to_string(home.dir.join(".claude.json")).unwrap();
    assert!(trusted.contains("hasTrustDialogAccepted"), "{trusted}");
    assert_eq!(run["reason"], Value::Null, "{run}");
    let answered = run["answered"].as_array().unwrap();
    let noted: Vec<(&str, &str)> = (answered.iter())
        .map(|one| (one["asked"].as_str().unwrap(), one["do"].as_str().unwrap()))
        .collect();
    assert_eq!(
        noted,
        [
            ("npm test -- --ci && npm run build", "allow"),
            ("docs/a.md", "allow"),
            ("rm -rf dist", "deny")
        ]
    );
    assert_eq!(answered[2]["rules"][0]["match"], "rm *");
    assert!(run["last"].as_str().unwrap().contains("不要删除"), "{run}");
    let table = home.kuai(&["task", "answers", &id]);
    assert!(table.contains("修改文件 docs/* → 允许"), "{table}");

    // 没写明的：一直等人，不算在运行，旁边的不受影响
    home.kuai(&[
        "task",
        "set",
        "更新",
        "--prompt",
        "run: npm test; make deploy",
    ]);
    let id = work.start("更新");
    let run = home.wait("等人", || {
        let run = work.run(&id);
        let term = run["term"].as_str()?;
        let info = home.api("session.get", json!({ "id": term }));
        (info["talk"]["status"] == "waiting").then_some(run)
    });
    assert!(run["answered"].is_null() && run["deadline"].is_null());
    // 人答了接着干
    let term = run["term"].as_str().unwrap();
    let ask = home.api("session.get", json!({ "id": term }))["talk"]["ask"]["ask"].clone();
    let choice = ask["choices"][0]["id"].clone();
    home.api(
        "chat.answer",
        json!({"id": term, "ask": ask["id"], "choice": choice}),
    );
    let run = work.answered(&id);
    assert!(run["answered"].is_null());
    assert_eq!(work.acts().last().unwrap(), "+ npm test; make deploy");
}

#[test]
fn 等人回答有时限_到了结束这次_照规则重试() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    let rules = [
        "--command",
        &command,
        "--prompt",
        "run: make deploy",
        "--answer-within",
        "6s",
        "--retry",
        "1",
        "--retry-every",
        "1s",
    ];
    work.add("发布", &rules);
    let shown = home.kuai(&["task", "show", "发布"]);
    assert!(shown.contains("重试 1 次，间隔 1 秒"), "{shown}");
    let first = work.start("发布");
    let waiting = home.wait("在等人回答", || {
        Some(work.run(&first)).filter(|run| run["deadline"].is_string())
    });
    assert_eq!(waiting["asked"], "运行 make deploy");
    assert!(home.kuai(&["task", "runs"]).contains("等待回答 · "));
    // 等着什么，一路怎么变的：对不上时打出来
    let seen = std::cell::RefCell::new(Vec::<String>::new());
    let runs = home.wait("两次都超时", || {
        let runs = work.runs();
        for run in &runs {
            let now = format!("{} {} {}", run["id"], run["asked"], run["end"]);
            let mut seen = seen.borrow_mut();
            if !seen.contains(&now) {
                seen.push(now);
            }
        }
        (runs.len() == 2 && runs.iter().all(|run| run["end"] == "timeout")).then_some(runs)
    });
    let (again, first) = (&runs[0], &runs[1]);
    assert_eq!(
        (&again["trigger"], &again["attempt"]),
        (&json!("retry"), &json!(1))
    );
    for run in [first, again] {
        assert!(!run["ended"].is_null() && run["deadline"].is_null() && run["retry"].is_null());
        assert_eq!(run["asked"], "运行 make deploy", "{:#?}", seen.borrow());
        assert_eq!(run["reason"], "等待确认超过 6 秒");
    }
    // 次数用完了，不再跑
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(work.runs().len(), 2);
    assert!(work.acts().is_empty());
}

#[test]
fn 额度用完_重置以后接着跑_或者结束() {
    let Some(mut home) = Home::new() else { return };
    home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    home.env.push(("FR_KUAID_TASK_RESUME".into(), "0".into()));
    let work = Work::at(home);
    let home = &work.home;
    let command = claude(home);
    let (_, stamp) = full_until(home, 30);
    work.add("更新", &["--command", &command, "--prompt", "full"]);
    let id = work.start("更新");
    let run = home.wait("查到什么时候重置", || {
        Some(work.run(&id)).filter(|run| run["limit"]["resets"].is_string())
    });
    assert_eq!(run["limit"]["resets"], stamp);
    assert!(run["end"].is_null() && run["ended"].is_null());
    assert!(home.kuai(&["task", "runs"]).contains("等待额度重置 · "));
    // 换成新程序照样等
    home.run(&[
        "api",
        "daemon.upgrade",
        &json!({ "exe": home.exe }).to_string(),
    ]);
    let run = home.wait("接着干完", || {
        Some(work.run(&id)).filter(|run| run["end"] == "ok" || !run["ended"].is_null())
    });
    assert_eq!(run["end"], "ok", "{run}");
    assert!(run["last"].as_str().unwrap().contains("继续"), "{run}");
    assert!(run["limit"].is_null());

    home.kuai(&["task", "set", "更新", "--on-quota", "stop", "--retry", "3"]);
    let id = work.start("更新");
    let run = home.wait("结束", || {
        Some(work.run(&id)).filter(|run| !run["ended"].is_null())
    });
    assert_eq!(
        (&run["end"], &run["reason"]),
        (&json!("failed"), &json!("已达到用量上限"))
    );
    assert!(run["retry"].is_null(), "等也没用的不重试");
}

/// 普通会话停在上限上：照主机的开关，到点发「继续」；在会话里关了的不发，再打开的接着发。
#[test]
fn 会话额度用完_重置以后自动继续_关了的不动() {
    let Some(mut home) = Home::new() else { return };
    home.env.push(("FR_KUAID_TASK_RESUME".into(), "0".into()));
    let home = &home;
    let command = claude(home);
    let config = home.dir.join("fake/config");
    let add = ["preset", "add", "--name", "替身", "--program", "claude"];
    let more = ["--home", &*config.to_string_lossy(), "--command", &command];
    home.kuai(&[&add[..], &more[..]].concat());
    let cwd = home.dir.to_string_lossy().into_owned();
    let open = |name: &str| {
        let new = ["session", "new", "-q", "--chat", "替身", "--name", name];
        let term = home.kuai(&[&new[..], &["--cwd", &cwd]].concat());
        home.talking(&term, "idle");
        term
    };
    let went = |term: &str| {
        let ask = json!({ "id": term, "before": 1000, "limit": 1000 }).to_string();
        // 刚换了程序的还没读好
        let page: Value =
            serde_json::from_str(&home.run(&["api", "chat.history", &ask]).1).unwrap_or_default();
        (page["items"].as_array().into_iter().flatten())
            .any(|item| item["kind"] == "user" && item["text"] == "继续")
    };
    // 开关现在是 `on`、查到了什么时候重置（关着的不查）
    let rest = |term: &str, on: bool| {
        let events = Events::new(home, term);
        let event = events.until("开关", |event| {
            let info = match event["ev"].as_str() {
                Some("snapshot") => &event["info"],
                _ => event,
            };
            info["rest"]["on"] == on && (!on || info["rest"]["at"].is_u64())
        });
        match event["ev"] == "snapshot" {
            true => event["info"]["rest"].clone(),
            false => event["rest"].clone(),
        }
    };
    let (kept, shut) = (open("继续干"), open("不动"));
    let (resets, _) = full_until(home, 45);
    for term in [&kept, &shut] {
        home.kuai(&["session", "send", term, "full"]);
    }
    assert_eq!(rest(&kept, true)["at"], resets);
    rest(&shut, true);
    home.kuai(&["session", "auto-continue", &shut, "--off"]);
    rest(&shut, false);
    // 换成新程序照样等
    let exe = json!({ "exe": home.exe }).to_string();
    home.run(&["api", "daemon.upgrade", &exe]);
    home.wait("到点继续", || went(&kept).then_some(()));
    home.talking(&kept, "idle");
    std::thread::sleep(Duration::from_secs(3));
    assert!(!went(&shut));
    home.kuai(&["session", "auto-continue", &shut]);
    home.wait("打开开关就继续", || went(&shut).then_some(()));

    // 主机上关了的，新停下的不动
    assert!(home.kuai(&["quota", "auto-continue"]).contains("已开启"));
    home.kuai(&["quota", "auto-continue", "off"]);
    let last = open("关了");
    full_until(home, 5);
    home.kuai(&["session", "send", &last, "full"]);
    rest(&last, false);
}

#[test]
fn 等着额度重置时常驻进程停了_记成中断() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    work.add("更新", &["--command", &command, "--prompt", "full"]);
    let id = work.start("更新");
    home.wait("等额度", || {
        Some(work.run(&id)).filter(|run| run["limit"].is_object())
    });
    home.stop();
    let run = work.run(&id);
    assert_eq!(run["end"], "interrupted", "{run}");
    assert!(run["limit"].is_null() && !run["ended"].is_null());
}

#[test]
fn 任务选了只读_预设写着跳过确认的换掉_接着聊的对话也是只读() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    // 配置目录另给：信任目录不写进用户自己的
    let config = home.dir.join("fake/config");
    let command = format!("{} --dangerously-skip-permissions", claude(home));
    let add = ["preset", "add", "--name", "替身", "--program", "claude"];
    let config = config.to_string_lossy();
    home.kuai(&[&add[..], &["--home", &*config, "--command", &command]].concat());
    let read = ["--preset", "替身", "--confirm", "read-only"];
    work.add("看一眼", &[&read[..], &["--prompt", "你好"]].concat());
    let only_plan = |line: &Value| {
        let line = line.as_str().unwrap();
        assert!(line.contains(" --permission-mode plan"), "{line}");
        assert!(!line.contains("dangerously"), "{line}");
    };
    let shown = home.json(&["task", "show", "看一眼"]);
    only_plan(&shown["launch"]["command"]);

    let id = work.start("看一眼");
    work.answered(&id);
    let next = home.api("task.continue", json!({ "run": id }));
    let term = next["id"].as_str().unwrap();
    home.talking(term, "idle");
    only_plan(&home.json(&["session", "show", term])["start"]["command"]);
}

#[test]
fn 全屏的_ai_跑完了_运行记录里有整段对话() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    home.write("fake/config/settings.json", r#"{"tui": "fullscreen"}"#);
    let config = home.dir.join("fake/config");
    let config = config.to_string_lossy();
    let add = ["preset", "add", "--name", "替身", "--program", "claude"];
    home.kuai(&[&add[..], &["--home", &*config, "--command", &command]].concat());
    work.add("评审", &["--preset", "替身", "--prompt", "看一下"]);
    let id = work.start("评审");
    let run = work.answered(&id);
    home.kuai(&["session", "close", run["term"].as_str().unwrap(), "--yes"]);
    let run = home.wait("结束", || {
        Some(work.run(&id)).filter(|run| run["ended"].is_string())
    });
    // 存下的只有最后一屏：各端照这个只显示对话
    let kept = (&run["screen"], &run["full_screen"]);
    assert_eq!(kept, (&json!(true), &json!(true)), "{run}");
    let ask = json!({ "id": format!("run:{id}"), "before": 0, "limit": 100 });
    let said = home.api("term.transcript", ask).to_string();
    assert!(
        said.contains("看一下") && said.contains("收到：看一下"),
        "{said}"
    );
    let file = home.kuai(&["task", "export", &id]);
    assert!(
        file.starts_with("# 评审\n") && file.contains("收到：看一下"),
        "{file}"
    );
}
