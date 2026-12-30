use super::*;
use fr_core::agent::{EditOp, TurnEnd};
use serde_json::json;

/// 一个临时的记录文件，一行行往里加。
struct Log {
    path: PathBuf,
    books: Books,
    time: u64,
}

impl Log {
    fn new(name: &str) -> Log {
        let path = std::env::temp_dir().join(format!(
            "agent-claude-records-{name}-{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        Log {
            path,
            books: Books::default(),
            time: 0,
        }
    }

    fn add(&mut self, mut value: Value) {
        use std::io::Write as _;
        self.time += 1;
        if value.get("uuid").is_some() {
            value["timestamp"] = format!("2026-12-19T10:00:{:02}.000Z", self.time).into();
        }
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(&self.path)
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    fn user(&mut self, uuid: &str, parent: Option<&str>, text: &str) {
        self.add(json!({"type": "user", "uuid": uuid, "parentUuid": parent,
            "origin": {"kind": "human"}, "message": {"role": "user", "content": text}}));
    }

    fn say(&mut self, uuid: &str, parent: &str, text: &str) {
        self.add(
            json!({"type": "assistant", "uuid": uuid, "parentUuid": parent,
            "version": "2.1.353", "effort": "high",
            "message": {"role": "assistant", "model": "claude-opus-5-5",
                "usage": {"input_tokens": 10, "cache_read_input_tokens": 990},
                "content": [{"type": "text", "text": text}]}}),
        );
    }

    fn call(&mut self, uuid: &str, parent: &str, id: &str, command: &str) {
        self.add(
            json!({"type": "assistant", "uuid": uuid, "parentUuid": parent,
            "message": {"role": "assistant", "model": "claude-opus-5-5",
                "content": [{"type": "tool_use", "id": id, "name": "Bash",
                             "input": {"command": command}}]}}),
        );
    }

    fn result(&mut self, uuid: &str, parent: &str, id: &str, out: &str) {
        self.add(json!({"type": "user", "uuid": uuid, "parentUuid": parent,
            "toolUseResult": {"stdout": out, "stderr": ""},
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": out}]}}));
    }

    fn done(&mut self, uuid: &str, parent: &str, ms: u64) {
        self.add(
            json!({"type": "system", "subtype": "turn_duration", "uuid": uuid,
            "parentUuid": parent, "durationMs": ms}),
        );
    }

    fn open(&self) -> Records {
        self.books.read(Some(&self.path), &RecordsAsk::default())
    }

    fn tail(&self, from: &Records) -> Records {
        let ask = RecordsAsk {
            mode: ReadMode::Tail,
            r#gen: Some(from.r#gen.clone()),
            tail: Some(from.tail.clone()),
            ..RecordsAsk::default()
        };
        self.books.read(Some(&self.path), &ask)
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn kinds(records: &Records) -> Vec<String> {
    (records.items.iter())
        .map(|rec| match &rec.item.body {
            Body::User { text, .. } => format!("user:{text}"),
            Body::Assistant { text } => format!("say:{text}"),
            Body::Command {
                command, output, ..
            } => format!("run:{command}={output}"),
            Body::Notice { text, .. } => format!("note:{text}"),
            Body::Error { .. } => "error".to_string(),
            Body::Turn { ms, outcome } => format!("turn:{ms}:{outcome:?}"),
            _ => "other".to_string(),
        })
        .collect()
}

#[test]
fn 自己写的提示两种语言都带着() {
    use fr_core::i18n::{Lang, scoped};
    let mut log = Log::new("english");
    log.user(
        "u1",
        None,
        "<task-notification><task-id>b1</task-id></task-notification>",
    );
    let records = log.open();
    let said = |lang: Lang| {
        let _lang = scoped(Some(lang));
        records.items[0].item.body.said().to_string()
    };
    assert_eq!(said(Lang::Zh), "后台任务有了结果");
    assert_eq!(said(Lang::En), "A background task has a result");
}

/// 后台任务叫醒的一轮没什么要说的，程序补一句占位：不显示。模型自己真的这么说的照样显示。
#[test]
fn 没有回复时补的占位_不显示() {
    let mut log = Log::new("quiet");
    log.user("u1", None, "跑一下测试");
    log.say("a1", "u1", "在跑了");
    let first = log.open();
    log.add(
        json!({"type": "assistant", "uuid": "a2", "parentUuid": "a1", "closesQuietTurn": true,
        "message": {"role": "assistant", "model": "<synthetic>", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "No response requested."}]}}),
    );
    let second = log.tail(&first);
    assert_eq!(kinds(&second), [] as [&str; 0]);
    log.say("a3", "a2", "No response requested.");
    assert_eq!(kinds(&log.tail(&second)), ["say:No response requested."]);
}

/// 放到后台的命令跑没跑完：做完的通知、`TaskStop` 停掉的都算完，中途说一声的不算。
#[test]
fn 放到后台的命令_跑完停掉以前都列着() {
    let mut log = Log::new("jobs");
    let going = |records: &Records| -> Vec<String> {
        let info = records.info.as_ref().unwrap();
        let jobs = info.background.iter().flatten();
        jobs.map(|job| job.id.clone()).collect()
    };
    let run = |log: &mut Log, uuid: &str, parent: &str, call: &str, detail: Value| {
        log.call(uuid, parent, call, "npm run build");
        log.add(
            json!({"type": "user", "uuid": format!("{uuid}r"), "parentUuid": uuid,
            "toolUseResult": detail, "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": call, "content": "好"}]}}),
        );
    };
    let told = |call: &str, status: &str| {
        format!(
            "<task-notification>\n<tool-use-id>{call}</tool-use-id>\n{status}<summary>x</summary>\n</task-notification>"
        )
    };
    log.user("u1", None, "渲成片");
    run(
        &mut log,
        "a1",
        "u1",
        "t1",
        json!({"backgroundTaskId": "b1"}),
    );
    run(
        &mut log,
        "a2",
        "a1r",
        "t2",
        json!({"backgroundTaskId": "b2"}),
    );
    run(&mut log, "a3", "a2r", "t3", json!({"stdout": "前台的不算"}));
    log.done("d1", "a3r", 100);
    let first = log.open();
    assert!(!first.open_turn, "答完了");
    assert_eq!(going(&first), ["b1", "b2"], "还有两条在跑");

    // 中途说一声：还在跑
    log.user("n0", Some("d1"), &told("t1", ""));
    assert_eq!(going(&log.open()), ["b1", "b2"]);
    log.user(
        "n1",
        Some("n0"),
        &told("t1", "<status>completed</status>\n"),
    );
    let second = log.tail(&first);
    assert_eq!(going(&second), ["b2"], "跑完的去掉");
    run(
        &mut log,
        "a4",
        "n1",
        "t4",
        json!({"message": "停了", "task_id": "b2"}),
    );
    assert_eq!(going(&log.tail(&second)), [""; 0], "停掉的去掉");

    // 回退到前面重说：起它的那几步不在当前这一支上了，命令还在跑
    run(
        &mut log,
        "a5",
        "a4r",
        "t5",
        json!({"backgroundTaskId": "b5"}),
    );
    run(
        &mut log,
        "a6",
        "a5r",
        "t6",
        json!({"backgroundTaskId": "b6"}),
    );
    log.user("u2", Some("a4r"), "换个做法");
    assert_eq!(going(&log.open()), ["b5", "b6"]);
    // 压缩对话时写的状态
    log.add(
        json!({"type": "attachment", "uuid": "s1", "parentUuid": "u2",
        "attachment": {"type": "task_status", "taskId": "b5", "status": "running"}}),
    );
    log.add(
        json!({"type": "attachment", "uuid": "s2", "parentUuid": "s1",
        "attachment": {"type": "task_status", "taskId": "b6", "status": "completed"}}),
    );
    assert_eq!(going(&log.open()), ["b5"]);
    // 上次退出时没跑完的，接着聊时合成一条说
    let left = "<task-notification>\n<task-id>b5</task-id>\n<task-id>b9</task-id>\n<status>stopped</status>\n</task-notification>";
    log.user("n3", Some("s2"), left);
    assert_eq!(going(&log.open()), [""; 0]);
}

/// 后台命令跑完的通知不另写一行：结果写回起它的那一步。找不到那一步的只写总结的头一行。
#[test]
fn 后台命令跑完_写回那一步_不另写一行() {
    let mut log = Log::new("behind");
    log.user("u1", None, "跑一下测试");
    let call = json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "message": {"role": "assistant",
        "content": [{"type": "tool_use", "id": "toolu_9", "name": "Bash",
            "input": {"command": "npm test", "run_in_background": true}}]}});
    log.add(call);
    log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1", "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "toolu_9", "content": "Command running in background with ID: b1"}]}}));
    log.say("a2", "r1", "在跑了");
    let first = log.open();
    assert_eq!(kinds(&first).len(), 3, "{:?}", kinds(&first));

    let told = |call: &str, status: &str, summary: &str| {
        format!(
            "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>{call}</tool-use-id>\n<status>{status}</status>\n<summary>{summary}</summary>\n</task-notification>"
        )
    };
    // 干活时来的
    let text = told(
        "toolu_9",
        "failed",
        "Background command \"npm test\" failed with exit code 3",
    );
    log.add(json!({"type": "attachment", "uuid": "n1", "parentUuid": "a2",
        "attachment": {"type": "queued_command", "prompt": text, "origin": {"kind": "task-notification"}}}));
    let second = log.tail(&first);
    let [RecItem { item, .. }] = &second.items[..] else {
        panic!("{:?}", second.items)
    };
    let Body::Command { exit, .. } = &item.body else {
        panic!("{item:?}")
    };
    assert_eq!(
        (&item.id[..], item.status, *exit),
        ("toolu_9", ItemStatus::Failed, Some(3))
    );

    // 停着的时候来的：另起一轮，也不写
    log.done("d1", "n1", 100);
    let third = log.tail(&second);
    log.user(
        "n2",
        Some("d1"),
        &told(
            "toolu_9",
            "completed",
            "Background command \"npm test\" completed (exit code 0)",
        ),
    );
    log.say("a3", "n2", "过了");
    let fourth = log.tail(&third);
    assert_eq!(
        kinds(&fourth),
        [
            "run:npm test=Command running in background with ID: b1",
            "say:过了"
        ]
    );
    assert_eq!(fourth.items[0].item.status, ItemStatus::Done);

    // 对话里没有那一步
    let long = format!(
        "Background command \"a 2&gt;&amp;1\nb{}\" completed",
        "x".repeat(300)
    );
    log.user("n3", Some("a3"), &told("toolu_0", "completed", &long));
    let last = log.tail(&fourth);
    assert_eq!(
        kinds(&last).last().unwrap(),
        "note:Background command \"a 2>&1…"
    );
}

#[test]
fn 跟着记录一步步出条目_一轮结束认专门的那一行() {
    let mut log = Log::new("steps");
    // 记录还没建
    let none = log.books.read(None, &RecordsAsk::default());
    assert!(none.items.is_empty() && !none.open_turn);

    log.add(json!({"type": "permission-mode", "permissionMode": "acceptEdits"}));
    log.user("u1", None, "跑一下测试");
    let first = log.open();
    assert_eq!(kinds(&first), ["user:跑一下测试"]);
    assert!(first.open_turn);
    assert_eq!(first.info.as_ref().unwrap().mode.as_deref(), Some("edits"));

    // 一轮没做完：中间的说明、工具调用陆续出来
    log.say("a1", "u1", "先看看有哪些测试");
    log.call("a2", "a1", "toolu_1", "cargo test");
    let second = log.tail(&first);
    assert_eq!(kinds(&second), ["say:先看看有哪些测试", "run:cargo test="]);
    assert_eq!(second.items[1].item.status, ItemStatus::Running);
    assert_eq!(second.items[1].item.id, "toolu_1");
    assert!(second.open_turn);
    let info = second.info.as_ref().unwrap();
    assert_eq!(info.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(info.context, Some(ContextUse { used: 1000, max: 0 }));

    // 结果回来：改的是原来那一条，修订号加一
    log.result("r1", "a2", "toolu_1", "ok. 12 passed");
    let third = log.tail(&second);
    assert_eq!(kinds(&third), ["run:cargo test=ok. 12 passed"]);
    assert_eq!(third.items[0].item.id, "toolu_1");
    assert_eq!(
        (third.items[0].rev, third.items[0].item.status),
        (2, ItemStatus::Done)
    );
    assert!(third.info.is_none());

    log.say("a3", "r1", "都过了");
    log.done("d1", "a3", 4200);
    let fourth = log.tail(&third);
    assert_eq!(kinds(&fourth), ["say:都过了", "turn:4200:Done"]);
    assert_eq!(fourth.items[1].stop, Some(Stop::Done));
    assert!(!fourth.open_turn);
    // 没有新的：什么都不给
    let fifth = log.tail(&fourth);
    assert!(fifth.items.is_empty() && fifth.r#gen == first.r#gen);

    // 重新打开：整份一样
    let again = log.open();
    assert_eq!(
        kinds(&again),
        [
            "user:跑一下测试",
            "say:先看看有哪些测试",
            "run:cargo test=ok. 12 passed",
            "say:都过了",
            "turn:4200:Done"
        ]
    );
    assert!(again.items.iter().all(|rec| rec.item.turn == 1));
}

#[test]
fn 干活途中说的话记成了思考_照样当正文() {
    let mut log = Log::new("updates");
    log.user("u1", None, "左边的图怎么看不全");
    let think = |uuid: &str, parent: &str, display: &str, text: &str| {
        json!({"type": "assistant", "uuid": uuid, "parentUuid": parent,
            "thinkingDisplay": display,
            "message": {"role": "assistant", "model": "claude-opus-5-6",
                "content": [{"type": "thinking", "thinking": text, "signature": "x"}]}})
    };
    log.add(think("a1", "u1", "updates", "先看现在的写法。\n\n"));
    log.add(think("a2", "a1", "updates", ""));
    log.add(think("a3", "a2", "summarized", "用户想看全部的图"));
    log.call("a4", "a3", "toolu_1", "ls");
    let records = log.open();
    let kinds = kinds(&records);
    assert_eq!(kinds[1..], ["say:先看现在的写法。", "other", "run:ls="]);
    assert!(matches!(records.items[2].item.body, Body::Reasoning { .. }));
}

#[test]
fn 同时发出的几个调用_结果不在这一支上也对得回去() {
    let mut log = Log::new("parallel");
    log.user("u1", None, "看两个文件");
    log.call("a1", "u1", "toolu_1", "cat a");
    log.call("a2", "a1", "toolu_2", "cat b");
    let first = log.open();
    assert_eq!(
        kinds(&first),
        ["user:看两个文件", "run:cat a=", "run:cat b="]
    );
    // 第一个结果的父编号指着第一个调用，不是末尾
    log.result("r1", "a1", "toolu_1", "AAA");
    let second = log.tail(&first);
    assert_eq!(kinds(&second), ["run:cat a=AAA"]);
    assert_eq!(second.r#gen, first.r#gen);
    log.result("r2", "a2", "toolu_2", "BBB");
    // 接着写的那一行父编号指着后一个结果
    log.say("a3", "r2", "看完了");
    log.done("d1", "a3", 900);
    let third = log.tail(&second);
    assert_eq!(
        kinds(&third),
        ["run:cat b=BBB", "say:看完了", "turn:900:Done"]
    );
    assert_eq!(third.r#gen, first.r#gen);

    // 从头读一遍（结果 r1 不在从末尾往回找的那一支上）：一样
    let fresh = Books::default().read(Some(&log.path), &RecordsAsk::default());
    assert_eq!(
        kinds(&fresh),
        [
            "user:看两个文件",
            "run:cat a=AAA",
            "run:cat b=BBB",
            "say:看完了",
            "turn:900:Done"
        ]
    );
}

/// 子任务、MCP 工具的结果是一组文字块：先回来一个，别的还在跑。
#[test]
fn 几个子任务先回来一个_别的还在对话里() {
    let mut log = Log::new("agents");
    log.user("u1", None, "一起查");
    let mut parent = "u1".to_string();
    for n in 1..=3 {
        let uuid = format!("a{n}");
        let call = json!({"type": "tool_use", "id": format!("c{n}"), "name": "Agent",
            "input": {"description": format!("任务 {n}"), "subagent_type": "general", "prompt": "…"}});
        log.add(
            json!({"type": "assistant", "uuid": uuid, "parentUuid": parent,
            "message": {"role": "assistant", "content": [call]}}),
        );
        parent = uuid;
    }
    let first = log.open();
    let agents = |records: &Records| {
        (records.items.iter())
            .filter(|rec| {
                matches!(
                    rec.item.body,
                    Body::Tool {
                        class: ToolClass::Agent,
                        ..
                    }
                )
            })
            .count()
    };
    assert_eq!(agents(&first), 3);
    // 照它写的原样，键的先后也是
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&log.path)
        .unwrap();
    let raw = r#"{"parentUuid":"a1","type":"user","message":{"role":"user","content":[{"tool_use_id":"c1","type":"tool_result","content":[{"type":"text","text":"查到了"}]}]},"uuid":"r1","timestamp":"2026-12-19T10:01:00.000Z","toolUseResult":{"status":"completed","content":[{"type":"text","text":"查到了"}]}}"#;
    std::io::Write::write_all(&mut file, format!("{raw}\n").as_bytes()).unwrap();
    let next = log.tail(&first);
    assert_eq!((next.state, &next.r#gen), (RecordsState::Ok, &first.r#gen));
    assert_eq!(agents(&log.open()), 3);
    // 结果外面另有人说的话：照普通的行接
    assert!(speaks(br#"{"message":{"content":[{"type":"tool_result","tool_use_id":"c"},{"type":"text","text":"x"}]}}"#));
    assert!(!speaks(raw.as_bytes()));
}

/// 读到时文件已经写好、后来又改过：照写进去的算，不照现在磁盘上的。
#[test]
fn 新建的文件_行数照写进去的算() {
    let dir = std::env::temp_dir().join(format!("agent-claude-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.txt").to_string_lossy().into_owned();
    let content = (1..=40).map(|n| format!("第 {n} 行\n")).collect::<String>();
    for now in [content.clone(), format!("{content}后来加的\n")] {
        std::fs::write(&path, now).unwrap();
        let mut log = Log::new("write");
        log.user("u1", None, "写");
        log.add(json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "message": {"role": "assistant",
            "content": [{"type": "tool_use", "id": "c1", "name": "Write", "input": {"file_path": path, "content": content}}]}}));
        log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
            "toolUseResult": {"type": "create", "filePath": path, "content": content, "structuredPatch": [], "originalFile": null},
            "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "c1", "content": "created"}]}}));
        let read = log.open();
        let file = read.items.iter().find_map(|rec| match &rec.item.body {
            Body::Edit { files, .. } => files.first(),
            _ => None,
        });
        let file = file.unwrap();
        assert_eq!((file.op, file.added, file.removed), (EditOp::Add, 40, 0));
    }
    let _ = std::fs::remove_dir_all(&dir);
    // 整份重写、没变样的：没有增减
    let mut body = tools::tool_body("Write", &json!({"file_path": path, "content": "一\n二\n"}));
    let same = json!({"type": "update", "content": "一\n二\n", "originalFile": "一\n二\n", "structuredPatch": []});
    tools::apply_result(&mut body, "", &same, false);
    let Body::Edit { files, .. } = body else {
        panic!()
    };
    assert_eq!(
        (files[0].op, files[0].added, files[0].removed),
        (EditOp::Update, 0, 0)
    );
}

#[test]
fn 回退以后换代_只给当前这一支() {
    let mut log = Log::new("rewind");
    log.user("u1", None, "第一句");
    log.say("a1", "u1", "回答一");
    log.done("d1", "a1", 100);
    log.user("u2", Some("d1"), "第二句");
    log.say("a2", "u2", "回答二");
    log.done("d2", "a2", 100);
    let first = log.open();
    // 回退到第一轮之后，改说别的：新的一行接在 d1 后面
    log.user("u3", Some("d1"), "换个说法");
    let tail = log.tail(&first);
    assert_ne!(tail.r#gen, first.r#gen);
    assert!(tail.items.is_empty());
    let second = log.open();
    assert_eq!(
        kinds(&second),
        [
            "user:第一句",
            "say:回答一",
            "turn:100:Done",
            "user:换个说法"
        ]
    );
    assert!(second.open_turn);
    // 旧一代的游标翻不了页
    let ask = RecordsAsk {
        mode: ReadMode::Before,
        r#gen: Some(first.r#gen.clone()),
        head: Some("3".into()),
        ..RecordsAsk::default()
    };
    let before = log.books.read(Some(&log.path), &ask);
    assert!(before.items.is_empty() && before.r#gen == second.r#gen);
}

#[test]
fn 打断_报错_压缩_本地命令_排队的话() {
    let mut log = Log::new("stops");
    log.user("u1", None, "写个长的");
    log.call("a1", "u1", "toolu_1", "sleep 100");
    log.user(
        "x1",
        Some("a1"),
        "[Request interrupted by user for tool use]",
    );
    let first = log.open();
    assert_eq!(
        kinds(&first),
        ["user:写个长的", "run:sleep 100=", "turn:2000:Stopped"]
    );
    assert_eq!(first.items[1].item.status, ItemStatus::Stopped);
    assert_eq!(first.items[2].stop, Some(Stop::Interrupted));
    assert!(matches!(
        first.items[2].item.body,
        Body::Turn {
            outcome: TurnEnd::Stopped,
            ..
        }
    ));

    // 本地命令：出了结果就算这一轮完了
    log.user(
        "u2",
        Some("x1"),
        "<command-name>/model</command-name><command-args>opus</command-args>",
    );
    log.user(
        "u3",
        Some("u2"),
        "<local-command-stdout>Set model to opus</local-command-stdout>",
    );
    let second = log.tail(&first);
    assert_eq!(
        kinds(&second),
        ["user:/model opus", "note:Set model to opus", "turn:0:Done"]
    );
    assert!(!second.open_turn);

    // 2.1.353 的写法：输出是一行 system，空的也算做完
    log.user("k1", Some("u3"), "<command-name>/clear</command-name>");
    log.add(
        json!({"type": "system", "subtype": "local_command", "uuid": "k2",
        "parentUuid": "k1", "content": "<local-command-stdout></local-command-stdout>"}),
    );
    let cleared = log.tail(&second);
    assert_eq!(kinds(&cleared), ["user:/clear", "turn:0:Done"]);
    assert!(!cleared.open_turn);

    // 重新连接 MCP 服务的不是对话：它和它的结果都不写
    log.user(
        "m1",
        Some("k2"),
        "<command-name>/mcp</command-name><command-message>mcp</command-message><command-args>reconnect fake</command-args>",
    );
    let hushed = log.tail(&cleared);
    assert!(kinds(&hushed).is_empty() && !hushed.open_turn);
    log.add(
        json!({"type": "system", "subtype": "local_command", "uuid": "m2",
        "parentUuid": "m1", "content": "<local-command-stdout>Reconnected to fake.</local-command-stdout>"}),
    );
    let hushed = log.tail(&hushed);
    assert!(kinds(&hushed).is_empty() && !hushed.open_turn);
    log.user("k3", Some("m2"), "<command-name>/clear</command-name>");
    log.add(
        json!({"type": "system", "subtype": "local_command", "uuid": "k4",
        "parentUuid": "k3", "content": "<local-command-stdout>好了</local-command-stdout>"}),
    );
    let cleared = log.tail(&hushed);
    assert_eq!(kinds(&cleared), ["user:/clear", "note:好了", "turn:0:Done"]);
    let second = cleared;

    // 额度用完
    log.user("u4", Some("k4"), "继续");
    log.add(
        json!({"type": "assistant", "uuid": "e1", "parentUuid": "u4",
        "isApiErrorMessage": true, "error": "rate_limit", "apiErrorStatus": 429,
        "message": {"role": "assistant", "model": "<synthetic>", "content": [
            {"type": "text", "text": "You've hit your usage limit · resets 3pm"}]}}),
    );
    let third = log.tail(&second);
    assert_eq!(
        kinds(&third)[1..],
        ["error".to_string(), "turn:1000:Failed".to_string()]
    );
    assert_eq!(third.items[2].stop, Some(Stop::Limit));

    // 压缩：父编号是空的，另有一个接回压缩前的；压缩时垫的总结不算人说的话
    log.add(
        json!({"type": "system", "subtype": "compact_boundary", "uuid": "c1",
        "parentUuid": null, "logicalParentUuid": "e1",
        "compactMetadata": {"preTokens": 150000, "postTokens": 9000}}),
    );
    log.add(
        json!({"type": "user", "uuid": "s1", "parentUuid": "c1", "isCompactSummary": true,
        "message": {"role": "user", "content": "This session is being continued…"}}),
    );
    log.user("u5", Some("s1"), "接着干");
    log.say("a5", "u5", "好");
    // 干活时排着队发的话，中途交给模型
    log.add(
        json!({"type": "attachment", "uuid": "q1", "parentUuid": "a5",
        "attachment": {"type": "queued_command", "prompt": "顺便把文档也改了",
                       "origin": {"kind": "human"}}}),
    );
    log.done("d5", "q1", 500);
    let fourth = log.tail(&third);
    assert_eq!(fourth.r#gen, first.r#gen);
    let got = kinds(&fourth);
    assert!(got[0].starts_with("note:"));
    assert_eq!(
        got[1..],
        [
            "user:接着干",
            "say:好",
            "user:顺便把文档也改了",
            "turn:500:Done"
        ]
    );
    // 从头读：压缩前的也在
    let fresh = Books::default().read(Some(&log.path), &RecordsAsk::default());
    assert_eq!(
        kinds(&fresh).first().map(String::as_str),
        Some("user:写个长的")
    );
}

#[test]
fn 干活时说的话先排着_交给模型了才算说过() {
    let mut log = Log::new("queue");
    let op = |log: &mut Log, operation: &str, content: Option<&str>| {
        log.time += 1;
        let at = format!("2026-12-19T10:00:{:02}.000Z", log.time);
        let mut line = json!({"type": "queue-operation", "operation": operation, "timestamp": at});
        if let Some(content) = content {
            line["content"] = content.into();
        }
        log.add(line);
    };
    let queued = |records: &Records| -> Option<Vec<(String, usize)>> {
        let queued = records.info.as_ref()?.queued.as_ref()?;
        Some((queued.iter().map(|one| (one.text.clone(), one.images))).collect())
    };
    let said = |text: &str, images: usize| (text.to_string(), images);
    log.user("u1", None, "写个长的");
    let first = log.books.read(Some(&log.path), &RecordsAsk::default());
    // 没写过进队出队：看不出来
    assert_eq!(queued(&first), None);

    // 后台任务的结果也排在里面，不列
    op(
        &mut log,
        "enqueue",
        Some("<task-notification>\n<summary>好了</summary>\n</task-notification>"),
    );
    op(&mut log, "enqueue", Some("[Image #7] [Image #8] 时间不对"));
    op(&mut log, "enqueue", Some("顺便 改文档"));
    let second = log.tail(&first);
    let both = [said("时间不对", 2), said("顺便 改文档", 0)];
    assert_eq!(queued(&second), Some(both.to_vec()));
    let at = second.info.as_ref().unwrap().queued.as_ref().unwrap()[0].at;
    assert!(at > first.items[0].item.at);

    // 中途交给了模型：带着图
    op(&mut log, "remove", Some("[Image #7] [Image #8] 时间不对"));
    log.add(json!({"type": "attachment", "uuid": "q1", "parentUuid": "u1",
        "attachment": {"type": "queued_command", "imagePasteIds": [7, 8], "origin": {"kind": "human"},
            "prompt": [
                {"type": "text", "text": "[Image #7] [Image #8] 时间不对，像 [Image #9]"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "REVG"}}]}}));
    let third = log.tail(&second);
    assert_eq!(queued(&third), Some(vec![said("顺便 改文档", 0)]));
    let [RecItem { item, .. }] = &third.items[..] else {
        panic!("{:?}", third.items);
    };
    let Body::User { text, images } = &item.body else {
        panic!("{item:?}");
    };
    // 人自己写的记号留着
    assert_eq!(text, "时间不对，像 [Image #9]");
    let images: Vec<_> = images
        .iter()
        .map(|one| (&one.id[..], &one.mime[..]))
        .collect();
    assert_eq!(images, [("q1:0", "image/png"), ("q1:1", "image/jpeg")]);
    assert_eq!(image(&log.path, "q1:1").unwrap().data, "REVG");

    // 这一轮完了轮到后面那句，任务的结果还排着：不写是哪一个，照接着写的那句认
    op(&mut log, "dequeue", None);
    let waiting = log.tail(&third);
    assert_eq!(queued(&waiting), None);
    log.user("u2", Some("q1"), "顺便 改文档");
    let fourth = log.tail(&waiting);
    assert_eq!(queued(&fourth), Some(vec![]));
    // 从头读的一样
    let fresh = Books::default().read(Some(&log.path), &RecordsAsk::default());
    assert_eq!(queued(&fresh), Some(vec![]));

    // 轮到的有一句对不上（程序自己换了写法）：都轮到了再一起去掉
    op(&mut log, "enqueue", Some("/deploy now"));
    op(&mut log, "enqueue", Some("再来一遍"));
    op(&mut log, "dequeue", None);
    op(&mut log, "dequeue", None);
    log.user("u3", Some("u2"), "再来一遍");
    assert_eq!(
        queued(&log.tail(&fourth)),
        Some(vec![said("/deploy now", 0)])
    );
    op(&mut log, "dequeue", None);
    let fifth = log.tail(&fourth);
    assert_eq!(queued(&fifth), Some(vec![]));
    // 人都取回去改了
    op(&mut log, "enqueue", Some("先这样"));
    assert_eq!(queued(&log.tail(&fifth)), Some(vec![said("先这样", 0)]));
    op(&mut log, "popAll", Some("先这样"));
    assert_eq!(queued(&log.tail(&fifth)), Some(vec![]));
}

#[test]
fn 翻页_文件换了一份_没了() {
    let mut log = Log::new("pages");
    let mut parent = None;
    for turn in 0..30 {
        let (u, a, d) = (format!("u{turn}"), format!("a{turn}"), format!("d{turn}"));
        log.user(&u, parent.as_deref(), &format!("问 {turn}"));
        log.say(&a, &u, &format!("答 {turn}"));
        log.done(&d, &a, 10);
        parent = Some(d);
    }
    let ask = RecordsAsk {
        limit: 6,
        ..RecordsAsk::default()
    };
    let last = log.books.read(Some(&log.path), &ask);
    assert_eq!(kinds(&last).first().map(String::as_str), Some("user:问 28"));
    assert!(last.more_before);
    let before = log.books.read(
        Some(&log.path),
        &RecordsAsk {
            mode: ReadMode::Before,
            r#gen: Some(last.r#gen.clone()),
            head: Some(last.head.clone()),
            limit: 6,
            ..RecordsAsk::default()
        },
    );
    assert_eq!(
        kinds(&before).first().map(String::as_str),
        Some("user:问 26")
    );
    assert_eq!(
        kinds(&before).last().map(String::as_str),
        Some("turn:10:Done")
    );
    // 往后追只给打开的那一段之后变了的
    log.user("z1", parent.as_deref(), "新的一句");
    assert_eq!(kinds(&log.tail(&last)), ["user:新的一句"]);

    // 读到半行：等它写完
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&log.path)
            .unwrap();
        write!(
            file,
            "{{\"type\":\"assistant\",\"uuid\":\"zz\",\"parentUuid\":\"z1\""
        )
        .unwrap();
    }
    assert!(log.tail(&last).items.len() == 1);

    // 换了一份（开头不一样了）：换代
    std::fs::write(&log.path, "").unwrap();
    log.user("n1", None, "另一个对话");
    let swapped = log.tail(&last);
    assert_ne!(swapped.r#gen, last.r#gen);
    assert_eq!(kinds(&log.open()), ["user:另一个对话"]);
    // 文件没了
    std::fs::remove_file(&log.path).unwrap();
    assert_eq!(log.open().state, RecordsState::Gone);
}

#[test]
fn 用户发的图_出在那句话上_照编号取得回来() {
    let mut log = Log::new("images");
    log.add(json!({"type": "user", "uuid": "u1", "parentUuid": null,
    "origin": {"kind": "human"}, "imagePasteIds": [1, 2],
    "message": {"role": "user", "content": [
        {"type": "text", "text": "[Image #1] [Image #2] 这两张是什么颜色"},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
        {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "REVG"}},
    ]}}));
    // 程序自己垫的那一行（写着图片的来源）不出条目
    log.add(json!({"type": "user", "uuid": "u2", "parentUuid": "u1", "isMeta": true,
        "message": {"role": "user", "content": [{"type": "text", "text": "[Image: source: /x/a.png]"}]}}));
    log.say("a1", "u2", "红的和蓝的");
    let records = log.open();
    let Body::User { text, images } = &records.items[0].item.body else {
        panic!("{:?}", records.items[0].item.body)
    };
    assert_eq!(text, "这两张是什么颜色");
    let ids: Vec<&str> = images.iter().map(|image| image.id.as_str()).collect();
    assert_eq!(ids, ["u1:0", "u1:1"]);
    assert_eq!(images[1].mime, "image/jpeg");

    let second = image(&log.path, "u1:1").unwrap();
    assert_eq!(
        (second.mime.as_str(), second.data.as_str()),
        ("image/jpeg", "REVG")
    );
    assert!(image(&log.path, "u1:2").is_none(), "没有第三张");
    assert!(image(&log.path, "a1:0").is_none(), "回答里没有图");
    assert!(image(&log.path, "u\"1:0").is_none());
}

#[test]
fn 说给子任务的图_存在会话目录里_照文件名取_不读别处的() {
    let mut log = Log::new("spilled");
    log.user("u1", None, "看看");
    log.add(json!({"type": "attachment", "uuid": "p1", "parentUuid": "u1",
        "attachment": {"type": "queued_command", "origin": {"kind": "human"},
            "prompt": "比一下 [Image not shown, read it from C:\\\\x [1]\\\\s\\\\tool-results\\\\a.png] \
                [Image not shown, read it from /etc/b.jpg] 这两张\n[Image not shown, read it from 别的]"}}));
    let records = log.open();
    let Body::User { text, images } = &records.items[1].item.body else {
        panic!("{:?}", records.items[1].item.body)
    };
    assert_eq!(text, "比一下 这两张\n[Image not shown, read it from 别的]");
    let ids: Vec<(&str, &str)> = (images.iter())
        .map(|image| (image.id.as_str(), image.mime.as_str()))
        .collect();
    assert_eq!(ids, [("p1:0", "image/png"), ("p1:1", "image/jpeg")]);

    let dir = log.path.with_extension("").join("tool-results");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.png"), "ABC").unwrap();
    let first = image(&log.path, "p1:0").unwrap();
    assert_eq!(
        (first.mime.as_str(), first.data.as_str()),
        ("image/png", "QUJD")
    );
    assert!(image(&log.path, "p1:1").is_none(), "只在会话自己的目录里找");
    let sub = log
        .path
        .with_extension("")
        .join(subs::DIR)
        .join("agent-a.jsonl");
    assert_eq!(spill_file(&sub, "a.png"), Some(dir.join("a.png")));
}

#[test]
fn 工具结果里的图_记在那次调用上_照编号取得回来() {
    let mut log = Log::new("tool-images");
    log.user("u1", None, "看一下这两张图");
    log.add(
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "version": "2.1.353",
        "message": {"role": "assistant", "model": "claude-fable-5-2", "content": [
            {"type": "tool_use", "id": "c1", "name": "Read", "input": {"file_path": "/x/a.png"}},
            {"type": "tool_use", "id": "c2", "name": "mcp__shots__take", "input": {}},
        ]}}),
    );
    // 两个结果在同一行：图连着数
    log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "c1", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}}]},
            {"type": "tool_result", "tool_use_id": "c2", "content": [
                {"type": "text", "text": "截好了"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "REVG"}}]},
        ]}}));
    let records = log.open();
    let shots = |at: usize| match &records.items[at].item.body {
        Body::Tool { images, output, .. } => (
            images
                .iter()
                .map(|image| image.id.clone())
                .collect::<Vec<_>>(),
            output.clone(),
        ),
        other => panic!("{other:?}"),
    };
    assert_eq!(shots(1), (vec!["r1:0".to_string()], String::new()));
    assert_eq!(shots(2), (vec!["r1:1".to_string()], "截好了".to_string()));
    let second = image(&log.path, "r1:1").unwrap();
    assert_eq!(
        (second.mime.as_str(), second.data.as_str()),
        ("image/jpeg", "REVG")
    );
    assert!(image(&log.path, "r1:2").is_none());
}

#[test]
fn 发给人的文件_图摆出来_别的列着_没发成的写原因() {
    let mut log = Log::new("sent");
    let dir = log.path.with_extension("files");
    std::fs::create_dir_all(dir.join("shots")).unwrap();
    std::fs::write(dir.join("shots/a.png"), "ABC").unwrap();
    std::fs::write(dir.join("page.html"), "<p>hi</p>").unwrap();
    let page = dir.join("page.html").to_string_lossy().into_owned();
    log.user("u1", None, "发给我看看");
    let send = |id: &str, files: Value, more: &str| {
        json!({"type": "tool_use", "id": id, "name": "SendUserFile",
            "input": {"files": files, "caption": "原型", "status": "normal", "display": more}})
    };
    log.add(
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "version": "2.1.358", "cwd": dir,
        "message": {"role": "assistant", "model": "claude-fable-5-2", "content": [
            send("c1", json!([page, "shots/a.png"]), "render"),
            send("c2", json!(["shots/a.png"]), "attach"),
            send("c3", json!(["none.png"]), "render"),
        ]}}),
    );
    log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "c1", "content": "2 files delivered to user."},
            {"type": "tool_result", "tool_use_id": "c3", "is_error": true, "content": "File not found: none.png"},
        ]}}));
    let records = log.open();
    let sent = |at: usize| match &records.items[at].item.body {
        Body::Sent { text, files } => (text.clone(), files.clone()),
        other => panic!("{other:?}"),
    };
    let (text, files) = sent(1);
    assert_eq!(text, "原型");
    assert_eq!((files[0].path.as_str(), files[0].size), (page.as_str(), 9));
    assert!(files[0].image.is_none());
    // 相对的路径照工作目录补全
    assert!(std::path::Path::new(&files[1].path).is_absolute());
    let shown = files[1].image.clone().unwrap();
    assert_eq!(
        (shown.id.as_str(), shown.mime.as_str()),
        ("c1/1", "image/png")
    );
    let got = image(&log.path, "c1/1").unwrap();
    assert_eq!(
        (got.mime.as_str(), got.data.as_str()),
        ("image/png", "QUJD")
    );
    assert!(image(&log.path, "c1/0").is_none(), "不是图");
    assert!(image(&log.path, "c9/0").is_none());
    // 当附件发的不摆出来
    assert!(sent(2).1[0].image.is_none());
    let Body::Tool { name, output, .. } = &records.items[3].item.body else {
        panic!("{:?}", records.items[3].item.body)
    };
    assert_eq!(
        (name.as_str(), output.as_str()),
        ("SendUserFile", "File not found: none.png")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn 代码审查的结论_写成一段回复() {
    let one = json!({"findings": [{"file": "src/a.rs", "line": 7, "summary": "会丢最后一行",
        "failure_scenario": "文件末尾没有换行时"}]});
    let Body::Assistant { text } = tools::tool_body("ReportFindings", &one) else {
        panic!()
    };
    assert_eq!(
        text,
        "1. **会丢最后一行**  \n   `src/a.rs:7`  \n   文件末尾没有换行时\n"
    );
    let none = tools::tool_body("ReportFindings", &json!({"findings": []}));
    assert_eq!(none.said(), "未发现问题");
}

#[test]
fn 子任务做的事_挂在起它的那次调用上() {
    use std::io::Write as _;
    let mut log = Log::new("subs");
    let dir = log.path.with_extension("").join("subagents");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let meta = |finished: bool| {
        std::fs::write(
            dir.join("agent-a1b2.meta.json"),
            json!({"agentType": "Explore", "toolUseId": "toolu_agent", "finished": finished})
                .to_string(),
        )
        .unwrap();
    };
    let sub = |value: Value| {
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(dir.join("agent-a1b2.jsonl"))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    };
    let sub_of = |records: &Records, at: usize| match &records.items[at].item.body {
        Body::Tool { sub, output, .. } => (sub.clone(), output.clone()),
        other => panic!("{other:?}"),
    };

    log.user("u1", None, "找找入口");
    log.add(
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "version": "2.1.353",
        "message": {"role": "assistant", "model": "claude-fable-5-2", "content": [
            {"type": "tool_use", "id": "toolu_agent", "name": "Agent", "input": {
                "description": "找入口", "subagent_type": "Explore", "prompt": "找 main"}},
        ]}}),
    );
    let first = log.open();
    assert_eq!(sub_of(&first, 1), (None, String::new()));

    // 子任务起来了、调了两个工具，主记录没动：那次调用照样更新
    meta(false);
    sub(
        json!({"type": "user", "uuid": "s0", "isSidechain": true, "agentId": "a1b2",
        "timestamp": "2026-12-19T10:01:00.000Z", "message": {"role": "user", "content": "找 main"}}),
    );
    sub(json!({"type": "api-request", "agentId": "a1b2", "params": {"model": "x"}}));
    sub(
        json!({"type": "assistant", "uuid": "s1", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:01.000Z", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "t1", "name": "Grep", "input": {"pattern": "fn main", "path": "/w"}},
            {"type": "tool_use", "id": "t2", "name": "Write", "input": {"file_path": "/w/a.txt", "content": "a\nb\n"}},
        ]}}),
    );
    sub(json!({"type": "user", "uuid": "s2", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:02.000Z", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "src/main.rs:1"}]}}));
    let second = log.tail(&first);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].rev, 2);
    let (steps, output) = sub_of(&second, 0);
    let steps = steps.unwrap();
    assert_eq!((steps.total, steps.steps.len()), (2, 2));
    assert_eq!(
        (steps.steps[0].status, steps.steps[1].status),
        (ItemStatus::Done, ItemStatus::Running)
    );
    // 只带画一行要的：不带对比
    assert!(matches!(
        &steps.steps[1].body,
        Body::Edit { files, .. } if files[0].hunks.is_empty() && files[0].added == 2
    ));
    assert!(output.is_empty());
    // 没有新的：不再给
    assert!(log.tail(&second).items.is_empty());

    // 起在后台的：调用的结果只是一句「已启动」；做完以后最后说的话当结果
    log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "toolUseResult": {"isAsync": true, "status": "async_launched", "agentId": "a1b2"},
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "toolu_agent", "content": [
                {"type": "text", "text": "Async agent launched successfully."}]}]}}));
    let third = log.tail(&second);
    assert_eq!(sub_of(&third, 0).1, "");
    assert_eq!(third.items[0].item.status, ItemStatus::Done);
    sub(
        json!({"type": "assistant", "uuid": "s3", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:03.000Z", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "找到了"}]}}),
    );
    assert!(log.tail(&third).items.is_empty());
    // 报告经专门的调用交回：不算一步，交了就是做完了（`meta.json` 里没写做完也认）
    sub(
        json!({"type": "assistant", "uuid": "s4", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:04.000Z",
        "message": {"role": "assistant", "stop_reason": "tool_use", "content": [
            {"type": "tool_use", "id": "t3", "name": "SubagentHandback",
             "input": {"message": "入口在 src/main.rs"}}]}}),
    );
    sub(json!({"type": "user", "uuid": "s5", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:05.000Z", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t3", "content": "ok"}]}}));
    let fourth = log.tail(&third);
    let (steps, output) = sub_of(&fourth, 0);
    assert_eq!(output, "入口在 src/main.rs");
    let steps = steps.unwrap();
    assert_eq!((steps.total, steps.steps.len()), (2, 2));
    // 做完了还没结果的那一步算停了
    assert_eq!(steps.steps[1].status, ItemStatus::Stopped);
    meta(true);
    assert!(log.tail(&fourth).items.is_empty());

    // 从头再读（另一个读的人）：一样
    let again = Books::default().read(Some(&log.path), &RecordsAsk::default());
    assert_eq!(sub_of(&again, 1), sub_of(&fourth, 0));
    let _ = std::fs::remove_dir_all(log.path.with_extension(""));
}

/// `/btw` 按 `f` 交给子任务、`/fork`：没有哪次调用起它，照样列着；说完了、停下了、断了很久的不列。
#[test]
fn 人分出来的子任务_跑着的时候列着() {
    use std::io::Write as _;
    let mut log = Log::new("fork");
    let dir = log.path.with_extension("").join("subagents");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    log.user("u1", None, "你好");
    let meta =
        json!({"agentType": "fork", "isFork": true, "description": "讲细一点", "name": "fork"});
    let row = |id: &str, ago: i64, role: &str, stop: Value, text: &str| {
        std::fs::write(dir.join(format!("agent-{id}.meta.json")), meta.to_string()).unwrap();
        let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
        let value = json!({"type": role, "uuid": format!("{id}{role}{ago}"), "isSidechain": true,
            "timestamp": at.to_rfc3339(), "message": {"role": role, "stop_reason": stop,
                "content": [{"type": "text", "text": text}]}});
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(dir.join(format!("agent-{id}.jsonl")))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    };
    row("run", 3, "user", Value::Null, "接着上面的答案做");
    row("old", 3600, "user", Value::Null, "接着上面的答案做");
    row(
        "cut",
        3,
        "user",
        Value::Null,
        "[Request interrupted by user]",
    );
    let going = |records: &Records| -> Vec<(String, String)> {
        let subs = records.info.clone().and_then(|info| info.subs);
        (subs.unwrap_or_default().into_iter())
            .map(|one| (one.talk.id, one.talk.title))
            .collect()
    };
    let first = log.open();
    assert_eq!(going(&first), [("run".to_string(), "讲细一点".to_string())]);
    row("run", 1, "assistant", json!("end_turn"), "做完了");
    assert!(going(&log.open()).is_empty());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn 起了名字放到后台的子任务_列在会话信息里_自己的对话单独读() {
    use std::io::Write as _;
    let mut log = Log::new("side");
    let dir = log.path.with_extension("").join("subagents");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 起了名字的不写是哪次调用起的
    let meta = json!({"agentType": "general-purpose", "name": "look", "description": "配色对比"});
    std::fs::write(dir.join("agent-alook-f2.meta.json"), meta.to_string()).unwrap();
    let sub = |value: Value| {
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(dir.join("agent-alook-f2.jsonl"))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    };
    let listed = |records: &Records| records.info.clone().and_then(|info| info.subs);

    log.user("u1", None, "派一个去做配色");
    log.add(
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "version": "2.1.358",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "tool_use", "id": "toolu_1", "name": "Agent", "input": {
                "name": "look", "description": "配色对比", "prompt": "出三套"}},
        ]}}),
    );
    log.add(json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "toolUseResult": {"status": "teammate_spawned", "agent_id": "alook-f2", "name": "look"},
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "toolu_1", "content": [
                {"type": "text", "text": "Spawned successfully."}]}]}}));
    sub(
        json!({"type": "user", "uuid": "s0", "isSidechain": true, "agentId": "alook-f2",
        "timestamp": "2026-12-19T10:01:00.000Z", "message": {"role": "user", "content":
            "<teammate-message teammate_id=\"main\" summary=\"配色 -> 紫\">\n出三套\n</teammate-message>"}}),
    );
    sub(
        json!({"type": "assistant", "uuid": "s1", "parentUuid": "s0", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:01.000Z", "message": {"role": "assistant",
            "model": "claude-opus-5-5", "stop_reason": "tool_use", "content": [
            {"type": "text", "text": "先看现在的"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}]}}),
    );
    let first = log.open();
    let going = listed(&first).unwrap();
    assert_eq!(going.len(), 1);
    let one = &going[0];
    assert_eq!(
        (
            one.talk.id.as_str(),
            one.talk.name.as_str(),
            one.talk.title.as_str()
        ),
        ("alook-f2", "look", "配色对比")
    );
    assert_eq!(one.talk.steps, 1);
    assert!(one.talk.at > 0 && one.last == one.talk.at + 1000);
    // 起它的那次调用上带着编号，点得进去
    let Body::Tool {
        sub: Some(hung), ..
    } = &first.items[1].item.body
    else {
        panic!("{:?}", first.items[1]);
    };
    assert_eq!((hung.id.as_str(), hung.total), ("alook-f2", 1));

    // 它自己的对话：派的话当用户说的，去掉外面那层
    let file = sub_record(&log.path, "alook-f2").unwrap();
    let side = log.books.read(Some(&file), &RecordsAsk::default());
    assert!(side.open_turn);
    assert_eq!(kinds(&side), ["user:出三套", "say:先看现在的", "run:ls="]);
    // 主对话里不出它的条目
    assert_eq!(first.items.len(), 2);

    // 又做了一步：主对话没动，列着的跟着变
    sub(
        json!({"type": "user", "uuid": "s2", "parentUuid": "s1", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:02.000Z", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "a.txt"}]}}),
    );
    sub(
        json!({"type": "assistant", "uuid": "s3", "parentUuid": "s2", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:03.000Z", "message": {"role": "assistant",
            "stop_reason": "tool_use", "content": [
            {"type": "tool_use", "id": "t2", "name": "SubagentHandback",
             "input": {"message": "三套都好了"}}]}}),
    );
    let second = log.tail(&first);
    assert_eq!(listed(&second), Some(Vec::new()));
    let side = log.books.read(Some(&file), &RecordsAsk::default());
    assert!(!side.open_turn);
    assert_eq!(
        kinds(&side),
        [
            "user:出三套",
            "say:先看现在的",
            "run:ls=a.txt",
            "say:三套都好了"
        ]
    );

    // 接着派活：又列出来
    sub(
        json!({"type": "user", "uuid": "s4", "parentUuid": "s3", "isSidechain": true,
        "timestamp": "2026-12-19T10:01:05.000Z", "message": {"role": "user", "content": "再来一套"}}),
    );
    let third = log.tail(&second);
    let row = |records: &Records| {
        let going = listed(records).unwrap();
        assert_eq!(going.len(), 1);
        let talk = &going[0].talk;
        (talk.title.clone(), talk.steps, talk.at)
    };
    let began = one.talk.at;
    // 时长、步数从这一次算起，写这一次派的话
    assert_eq!(row(&third), ("再来一套".into(), 0, began + 5000));

    // 做完了，隔了两分钟别的会话又派；它放到后台的命令回来接着干，还是那件
    let say = |uuid: &str, time: &str, text: &str| {
        json!({"type": "user", "uuid": uuid, "isSidechain": true, "agentId": "alook-f2",
            "timestamp": format!("2026-12-19T10:{time}.000Z"), "message": {"role": "user", "content": text}})
    };
    let done = |uuid: &str, time: &str| {
        json!({"type": "assistant", "uuid": uuid, "isSidechain": true,
            "timestamp": format!("2026-12-19T10:{time}.000Z"), "message": {"role": "assistant",
                "stop_reason": "end_turn", "content": [{"type": "text", "text": "好了"}]}})
    };
    sub(done("s5", "01:06"));
    let hand = "<teammate-message teammate_id=\"main\" summary=\"改 &amp; 查\">\n看两处\n</teammate-message>";
    sub(say("s6", "03:06", hand));
    let fourth = log.tail(&third);
    assert_eq!(row(&fourth), ("改 & 查".into(), 0, began + 126_000));
    sub(done("s7", "03:07"));
    sub(say(
        "s8",
        "03:20",
        "<task-notification>\n完了\n</task-notification>",
    ));
    let fifth = log.tail(&fourth);
    assert_eq!(row(&fifth), ("改 & 查".into(), 0, began + 140_000));
    // 干着时来的话不算另派
    sub(say("s9", "03:21", "顺便看看这个"));
    let sixth = log.tail(&fifth);
    assert!(listed(&sixth).is_none_or(|_| row(&sixth) == row(&fifth)));
    // 停下以后再说的算
    sub(say("s10", "03:22", "[Request interrupted by user]"));
    sub(say("s11", "03:30", "换个做法\n细节"));
    let seventh = log.tail(&sixth);
    assert_eq!(row(&seventh), ("换个做法".into(), 0, began + 150_000));
    // 被停下了（通知里写着是哪次调用的）：不再列
    log.time = 70;
    log.add(json!({"type": "user", "uuid": "n1", "parentUuid": "r1",
        "origin": {"kind": "task-notification"}, "message": {"role": "user", "content":
            "<task-notification>\n<tool-use-id>toolu_1</tool-use-id>\n<status>killed</status>\n<summary>停了</summary>\n</task-notification>"}}));
    let _ = std::fs::remove_dir_all(log.path.with_extension(""));

    // 编号不对的找不到
    assert!(sub_record(&log.path, "../x").is_none());
    assert!(sub_record(&log.path, "").is_none());
}

#[test]
fn 终端里敲的命令_当成一轮_输出换回原文() {
    let mut log = Log::new("typed");
    log.user("u1", None, "先说一句");
    log.say("a1", "u1", "好");
    log.done("d1", "a1", 100);
    let row = |uuid: &str, parent: &str, text: &str| {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "rowSource": "local",
            "message": {"role": "user", "content": text}})
    };
    log.add(row("b1", "d1", "<bash-input>echo \"<a> & b\"</bash-input>"));
    let first = log.open();
    assert!(first.open_turn);
    let running = &first.items.last().unwrap().item;
    assert_eq!((running.status, running.end), (ItemStatus::Running, None));

    // 新的版本把输出交给模型，它接着答
    let mut out = row(
        "b2",
        "b1",
        "<bash-stdout>&lt;a&gt; &amp; b</bash-stdout><bash-stderr>&amp;lt;</bash-stderr>",
    );
    out["turnPosition"] = json!({"promptIndex": 2, "turnIndex": 2});
    log.add(out);
    log.say("a2", "b2", "看到了");
    log.done("d2", "a2", 700);
    let all = log.open();
    assert_eq!(
        kinds(&all)[3..],
        [
            "user:!echo \"<a> & b\"",
            "run:echo \"<a> & b\"=<a> & b\n&lt;",
            "say:看到了",
            "turn:700:Done"
        ]
    );
    let run = &all.items[4].item;
    assert_eq!((run.status, run.turn), (ItemStatus::Done, 2));

    // 老的不交给模型：有了输出就完了
    log.add(row("b3", "d2", "<bash-input>false</bash-input>"));
    log.add(row(
        "b4",
        "b3",
        "<bash-stdout></bash-stdout><bash-stderr></bash-stderr><bash-exit-code>1</bash-exit-code>",
    ));
    let all = log.open();
    assert!(!all.open_turn);
    assert_eq!(kinds(&all)[7..9], ["user:!false", "run:false="]);
    let run = &all.items[8].item;
    assert_eq!(run.status, ItemStatus::Failed);
    assert!(matches!(run.body, Body::Command { exit: Some(1), .. }));
}

#[test]
fn 压缩对话时说的_记录里不写内容_留空列着() {
    let mut log = Log::new("compact-queue");
    log.user("u1", None, "做个慢的");
    log.done("d1", "u1", 100);
    let op = |log: &mut Log, operation: &str| {
        log.add(json!({"type": "queue-operation", "operation": operation,
            "timestamp": "2026-12-19T10:00:02.500Z"}));
    };
    let queued = |records: &Records| -> Vec<(String, usize)> {
        let queued = records.info.as_ref().and_then(|info| info.queued.clone());
        (queued.unwrap_or_default().into_iter())
            .map(|one| (one.text, one.images))
            .collect()
    };
    op(&mut log, "enqueue");
    assert_eq!(queued(&log.open()), [(String::new(), 0)]);
    op(&mut log, "dequeue");
    log.user("u2", Some("d1"), "压缩时说的");
    assert_eq!(queued(&log.open()), []);
}

#[test]
fn 排着队的命令_轮到了就不再排着() {
    let mut log = Log::new("typed-queue");
    log.user("u1", None, "跑一条命令");
    log.add(json!({"type": "queue-operation", "operation": "enqueue",
        "timestamp": "2026-12-19T10:00:02.500Z", "content": "echo 1"}));
    log.add(json!({"type": "queue-operation", "operation": "enqueue",
        "timestamp": "2026-12-19T10:00:02.600Z", "content": "再说一句"}));
    let queued = |records: &Records| -> Vec<String> {
        let queued = records.info.as_ref().and_then(|info| info.queued.clone());
        (queued.unwrap_or_default().into_iter())
            .map(|one| one.text)
            .collect()
    };
    assert_eq!(queued(&log.open()), ["echo 1", "再说一句"]);
    log.done("d1", "u1", 100);
    log.add(json!({"type": "queue-operation", "operation": "dequeue"}));
    log.add(
        json!({"type": "user", "uuid": "b1", "parentUuid": "d1", "rowSource": "local",
        "message": {"role": "user", "content": "<bash-input>echo 1</bash-input>"}}),
    );
    assert_eq!(queued(&log.open()), ["再说一句"]);
}
