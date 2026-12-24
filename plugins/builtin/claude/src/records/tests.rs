use super::*;
use fr_core::agent::TurnEnd;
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
fn 自己写的提示照界面语言() {
    use fr_core::i18n::{Lang, scoped};
    let _en = scoped(Some(Lang::En));
    let mut log = Log::new("english");
    log.user(
        "u1",
        None,
        "<task-notification><task-id>b1</task-id></task-notification>",
    );
    assert_eq!(kinds(&log.open()), ["note:A background task has a result"]);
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
    let second = cleared;

    // 额度用完
    log.user("u4", Some("k2"), "继续");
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
fn 图片的记号_去掉并数个数() {
    assert_eq!(strip_images("[Image #1] 看这张"), ("看这张".to_string(), 1));
    assert_eq!(strip_images("[Image #1] [Image #12]"), (String::new(), 2));
    assert_eq!(
        strip_images("前面 [Image #3] 后面"),
        ("前面 后面".to_string(), 1)
    );
    // 长得像、不是记号的照留
    assert_eq!(
        strip_images("[Image #] [Image #x]"),
        ("[Image #] [Image #x]".to_string(), 0)
    );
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
