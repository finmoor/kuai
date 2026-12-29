use super::*;
use crate::tests::*;
use fr_plugin::proto::{ReadMode, Records, RecordsAsk};
use serde_json::json;

fn ask(mode: ReadMode, of: Option<&Records>) -> RecordsAsk {
    RecordsAsk {
        mode,
        r#gen: of.map(|of| of.r#gen.clone()),
        tail: of.map(|of| of.tail.clone()),
        head: of.map(|of| of.head.clone()),
        ..RecordsAsk::default()
    }
}

/// 一份记录文件和读它的。
struct Kept {
    file: std::path::PathBuf,
    books: Books,
}

impl Kept {
    fn new(name: &str, entries: &[Value]) -> Kept {
        let file = temp(name).join("transcript_full.jsonl");
        write(&file, entries);
        Kept {
            file,
            books: Books::default(),
        }
    }

    fn open(&self) -> Records {
        self.read(&ask(ReadMode::Open, None))
    }

    fn tail(&self, of: &Records) -> Records {
        self.read(&ask(ReadMode::Tail, Some(of)))
    }

    fn read(&self, ask: &RecordsAsk) -> Records {
        self.books.read(Some(&self.file), ask).unwrap()
    }
}

fn load(name: &str, entries: &[Value]) -> Records {
    Kept::new(name, entries).open()
}

/// 各条照 JSON 看：没有的字段是 null。
fn json(answer: &Records) -> Vec<Value> {
    (answer.items.iter())
        .map(|item| serde_json::to_value(item).unwrap())
        .collect()
}

/// 各条的这几个字段。
fn fields(answer: &Records, names: &[&str]) -> Value {
    let row = |item: &Value| Value::from_iter(names.iter().map(|name| item[name].clone()));
    Value::from_iter(json(answer).iter().map(row))
}

#[test]
fn 一轮里的思考_命令_回答_往后追只给变了的() {
    let mut first = reply(1, 2, json!({ "thinking": "想一想" }));
    first["tool_calls"] = command("echo hi");
    let kept = Kept::new("turn", &[user(0, "跑一下", 1), first]);
    let one = kept.open();
    assert_eq!(
        fields(&one, &["kind", "status"]),
        json!([
            ["user", "done"],
            ["reasoning", "done"],
            ["command", "running"]
        ])
    );
    let items = json(&one);
    assert_eq!(items[0]["text"], "跑一下");
    assert_eq!(items[2]["command"], "echo hi");
    assert_eq!(items[2]["cwd"], "/work/demo");
    assert_eq!(items[2]["detail"], "Say hi");
    let info = one.info.clone().unwrap();
    assert!(one.open_turn);
    assert_eq!(info.model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(info.context, Some(ContextUse { used: 1000, max: 0 }));

    // 写到一半的一行先不要
    let next = "Command exited with code 3.\n\nCommand output:\n\r\nhi\r\n";
    let last = lines(&[reply(3, 6, json!({ "content": "好了" }))]);
    let (half, rest) = last.split_at(60);
    append(
        &kept.file,
        &format!("{}{half}", lines(&[result(2, 3, 5, next)])),
    );
    let two = kept.tail(&one);
    let names = ["id", "rev", "status", "exit", "output"];
    assert_eq!(fields(&two, &names), json!([["1.0", 2, "failed", 3, "hi"]]));
    assert_eq!(two.items[0].item.took(), Some(2000));
    assert!(two.open_turn);

    append(&kept.file, rest);
    let three = kept.tail(&two);
    assert_eq!(
        fields(&three, &["kind", "stop", "ms"]),
        json!([["assistant", null, null], ["turn", "done", 5000]])
    );
    assert!(!three.open_turn);
}

#[test]
fn 一轮的用时算上最后说的那一次() {
    let answer = |step, at| reply(step, at, json!({ "content": "好" }));
    let kept = Kept::new("spoken", &[user(0, "一", 1), answer(1, 1)]);
    // 记录里只写了几时开始说：照文件几时写的算到说完
    let wrote = |more: u64| {
        let file = std::fs::File::options().write(true).open(&kept.file);
        let when = std::time::Duration::from_millis(ms(0) + more);
        (file.unwrap().set_modified(std::time::UNIX_EPOCH + when)).unwrap();
    };
    let took = |answer: &Records| -> Vec<u64> {
        let turns = json(answer)
            .into_iter()
            .filter(|item| item["kind"] == "turn");
        turns.map(|item| item["ms"].as_u64().unwrap()).collect()
    };
    let add = |entries: &[Value]| append(&kept.file, &lines(entries));
    wrote(8600);
    let one = kept.open();
    assert_eq!(took(&one), [7000]);
    // 说完以后写的第二轮不影响第一轮；两轮一起读到的，前一轮不知道
    add(&[user(2, "二", 20), answer(3, 21)]);
    wrote(24_000);
    let two = kept.tail(&one);
    assert_eq!(took(&two), [4000]);
    add(&[
        user(4, "三", 30),
        answer(5, 30),
        user(6, "四", 40),
        answer(7, 40),
    ]);
    // 隔了很久才动过的，不是说完的时候
    wrote(3_000_000);
    assert_eq!(took(&kept.tail(&two)), [0, 0]);
    // 回退过，从头又读了一遍：知道的还在
    add(&[user(4, "改", 3100)]);
    assert_eq!(took(&kept.open()), [7000, 4000]);
}

#[test]
fn 文件变短了从头读_几兆大的读得完() {
    let mut entries = Vec::new();
    for turn in 0..400 {
        entries.push(user(turn * 2, &format!("第 {turn} 句"), turn));
        let said = json!({ "content": "字".repeat(4000) });
        entries.push(reply(turn * 2 + 1, turn, said));
    }
    let kept = Kept::new("short", &entries);
    assert!(kept.file.metadata().unwrap().len() > 4 << 20);
    let one = kept.read(&RecordsAsk {
        limit: 6,
        ..RecordsAsk::default()
    });
    assert_eq!((one.items.len(), one.items[5].item.turn), (6, 400));
    assert!(one.more_before);
    // 往前翻
    let before = kept.read(&RecordsAsk {
        limit: 6,
        ..ask(ReadMode::Before, Some(&one))
    });
    assert_eq!((before.items.len(), before.items[5].item.turn), (6, 398));

    let again = [user(0, "重来", 1), reply(1, 2, json!({ "content": "好" }))];
    write(&kept.file, &again);
    let two = kept.tail(&one);
    // 换了一代：kuaid 看到了会重新打开
    assert_ne!(two.r#gen, one.r#gen);
    assert_eq!(
        fields(&kept.open(), &["text"]),
        json!([["重来"], ["好"], [null]])
    );
}

#[test]
fn 重写过的_换成别的文件的从头读_没变的照旧() {
    let kept = Kept::new("swap", &[user(0, "一", 1), user(1, "二", 2)]);
    let one = kept.open();
    // 原地重写、更长：各条的编号还是那些，只说变了的
    let mut entries = vec![user(0, "一", 1), user(1, "四", 2), user(2, "五", 3)];
    write(&kept.file, &entries);
    let two = kept.tail(&one);
    assert_eq!(two.r#gen, one.r#gen);
    assert_eq!(
        fields(&two, &["id", "rev", "text"]),
        json!([["1", 2, "四"], ["t2", 1, null], ["2", 1, "五"]])
    );
    // 换成另一个文件，前面的一样
    entries.push(user(3, "六", 4));
    let other = kept.file.with_extension("new");
    write(&other, &entries);
    std::fs::rename(&other, &kept.file).unwrap();
    let three = kept.tail(&two);
    assert_eq!(three.r#gen, two.r#gen);
    assert_eq!(fields(&three, &["id", "rev"]), json!([["t3", 1], ["3", 1]]));
    // 前面的编号对不上了：换一代
    write(&kept.file, &[user(4, "七", 1)]);
    assert_ne!(kept.tail(&three).r#gen, three.r#gen);
}

#[test]
fn 没有的文件_用不了的游标() {
    use fr_plugin::proto::{At, RecordsState};
    let kept = Kept::new("gone", &[user(0, "一", 1)]);
    let one = kept.open();
    let odd = kept.read(&RecordsAsk {
        tail: Some("x".into()),
        ..ask(ReadMode::Tail, Some(&one))
    });
    assert_eq!(odd.state, RecordsState::Cursor);
    let far = kept.read(&RecordsAsk {
        head: Some("9".into()),
        ..ask(ReadMode::Before, Some(&one))
    });
    assert_eq!(far.state, RecordsState::Cursor);
    std::fs::remove_file(&kept.file).unwrap();
    assert_eq!(kept.open().state, RecordsState::Gone);
    // 运行中的还没说第一句话
    let none = kept.books.read(None, &RecordsAsk::default()).unwrap();
    assert_eq!(none.state, RecordsState::Gone);
    let live = RecordsAsk {
        at: Some(At::default()),
        ..RecordsAsk::default()
    };
    let none = kept.books.read(None, &live).unwrap();
    assert_eq!((none.state, none.items.len()), (RecordsState::Ok, 0));
    // 写坏了的行、空行跳过
    std::fs::write(&kept.file, "\n{坏\n[1]\n").unwrap();
    append(&kept.file, &lines(&[user(0, "好的", 1)]));
    assert_eq!(fields(&kept.open(), &["text"]), json!([["好的"]]));
}

#[test]
fn 改文件带着改动和行号_读文件_搜索_步骤_提问各是各的() {
    let calls = json!([
        { "name": "replace_file_content", "args": {
            "TargetFile": "/work/a.txt", "TargetContent": "一\n二\n三",
            "ReplacementContent": "一\n贰\n三" } },
        { "name": "write_to_file", "args": { "TargetFile": "/work/b.txt", "CodeContent": "b\n" } },
        { "name": "view_file", "args": { "AbsolutePath": "/work/a.txt", "StartLine": 1, "EndLine": 9 } },
        { "name": "grep_search", "args": { "SearchPath": "/work", "Query": "贰" } },
        { "name": "update_steps", "args": { "steps": [
            { "title": "先", "status": "done" }, { "title": "后", "status": "in_progress" }] } },
        { "name": "ask_question", "args": { "questions": [{ "question": "选哪个？" }] } },
    ]);
    let made = "Made 1 replacement in /work/a.txt starting at line 7 (+1/-1 lines).";
    let answer = load(
        "tools",
        &[
            user(0, "改", 1),
            reply(1, 2, json!({ "tool_calls": calls })),
            result(2, 3, 3, made),
            result(3, 3, 3, "Created /work/b.txt"),
            result(4, 3, 3, "1: 一"),
            result(5, 3, 3, "a.txt:8:贰"),
            result(6, 3, 3, "Steps updated"),
            result(7, 3, 3, "A1: 甲"),
        ],
    );
    let items = json(&answer);
    assert_eq!(
        items[1]["files"],
        json!([{ "path": "/work/a.txt", "op": "update", "added": 1, "removed": 1, "hunks": [
            { "old_start": 7, "new_start": 7, "lines": [" 一", "-二", "+贰", " 三"] }] }])
    );
    let added = &items[2]["files"][0];
    assert_eq!(
        json!([added["op"], added["hunks"][0]["lines"], added["added"]]),
        json!(["add", ["+b"], 1])
    );
    let part = |at: usize, names: &[&str]| {
        Value::from_iter(names.iter().map(|name| items[at][name].clone()))
    };
    assert_eq!(
        part(3, &["class", "target", "detail", "output"]),
        json!(["read", "/work/a.txt", "1-9", "1: 一"])
    );
    assert_eq!(part(4, &["class", "target"]), json!(["search", "贰"]));
    assert_eq!(
        items[5]["todos"],
        json!([{ "text": "先", "state": "done" }, { "text": "后", "state": "active" }])
    );
    assert_eq!(
        part(6, &["target", "output"]),
        json!(["选哪个？", "A1: 甲"])
    );
}

#[test]
fn 覆盖原有的文件_行号和改成更新都要() {
    let call =
        json!([{ "name": "write_to_file", "args": { "TargetFile": "/a", "CodeContent": "b" } }]);
    let made = "Overwrote /a starting at line 3";
    let entries = [
        user(0, "写", 1),
        reply(1, 2, json!({ "tool_calls": call })),
        result(2, 3, 3, made),
    ];
    let items = json(&load("overwrote", &entries));
    let file = &items[1]["files"][0];
    assert_eq!(
        (&file["op"], &file["hunks"][0]["new_start"]),
        (&json!("update"), &json!(3))
    );
}

#[test]
fn 截短的那份里参数再编码过一次() {
    let calls = json!([{ "name": "run_command", "args": {
        "CommandLine": r#""echo \"a\"""#, "Cwd": "\"/work" } }]);
    let mut entry = reply(1, 2, json!({ "tool_calls": calls }));
    entry.as_object_mut().unwrap().remove("response_id");
    let answer = load("cut-args", &[user(0, "跑", 1), entry]);
    let items = json(&answer);
    assert_eq!(items[1]["command"], r#"echo "a""#);
    assert_eq!(items[1]["cwd"], "\"/work");
}

#[test]
fn 拒绝了_打断了一次调用_这一轮就停下() {
    let mut no = result(
        2,
        3,
        4,
        "Encountered error in step execution: user denied permission",
    );
    no["status"] = "ERROR".into();
    no["error"] = "user denied permission for command".into();
    let ran = |line: &str| reply(1, 2, json!({ "tool_calls": command(line) }));
    let declined = load("declined", &[user(0, "删掉", 1), ran("rm x"), no]);
    assert_eq!(
        fields(&declined, &["kind", "status", "stop"]),
        json!([
            ["user", "done", null],
            ["command", "declined", null],
            ["turn", "done", "interrupted"]
        ])
    );
    assert_eq!(json(&declined)[1]["output"], "");
    assert!(!declined.open_turn);
    let mut canceled = result(2, 3, 4, "canceled");
    canceled["status"] = "CANCELED".into();
    let cut = load("canceled", &[user(0, "跑", 1), ran("sleep 9"), canceled]);
    assert_eq!(
        fields(&cut, &["kind", "status", "stop"]),
        json!([
            ["user", "done", null],
            ["command", "stopped", null],
            ["turn", "done", "interrupted"]
        ])
    );
}

#[test]
fn 没写完就说了下一句_空着步号的是出错了_没空的是打断了() {
    let cut = load("cut", &[user(0, "写诗", 1), user(1, "不写了", 5)]);
    assert_eq!(
        fields(&cut, &["kind", "stop"]),
        json!([["user", null], ["turn", "interrupted"], ["user", null]])
    );
    assert!(cut.open_turn);
    let broke = load("broke", &[user(0, "写诗", 1), user(2, "再来", 5)]);
    assert_eq!(
        fields(&broke, &["id", "kind", "stop"]),
        json!([
            ["0", "user", null],
            ["e1", "error", null],
            ["t1", "turn", "error"],
            ["2", "user", null]
        ])
    );
    let why = json(&broke).swap_remove(1);
    assert_eq!(why["text"], "本轮出错，记录中没有原因");
    assert_eq!(
        why["text_en"],
        "This turn failed. The record does not say why"
    );
}

/// 排着的话马上交出去：在跑的命令转到后台，前一轮是做完，不是停了。
#[test]
fn 命令转到后台就轮到下一句_前一轮不算停下() {
    let mut back = result(
        2,
        3,
        13,
        "Tool is running as a background task with task id: c1/task-2\n",
    );
    back["status"] = "RUNNING".into();
    let read = load(
        "parked",
        &[
            user(0, "跑", 1),
            reply(1, 2, json!({ "tool_calls": command("npm test") })),
            back,
            user(3, "甲\n乙", 14),
        ],
    );
    assert_eq!(
        fields(&read, &["kind", "stop"]),
        json!([
            ["user", null],
            ["command", null],
            ["turn", "done"],
            ["user", null]
        ])
    );
}

#[test]
fn 转到后台的命令_结果写回原来那一条() {
    let going = "Tool is running as a background task with task id: c1/task-2\nTask logs are available at: x\nLog output:\nhalf\n";
    let mut back = result(2, 3, 13, going);
    back["status"] = "RUNNING".into();
    let done = "Task id \"c1/task-2\" finished with result:\nDuration: 14s\nCommand exited with code 0.\n\nCommand output:\nall\n";
    let rows = [
        user(0, "跑", 1),
        reply(1, 2, json!({ "tool_calls": command("npm test") })),
        back,
        reply(3, 14, json!({ "content": "在跑" })),
        system(4, 20, "c1/task-2", done),
        reply(5, 21, json!({ "content": "过了" })),
    ];
    // 跑完以前列着
    let jobs = |records: &Records| -> Vec<String> {
        let info = records.info.as_ref().unwrap();
        let jobs = info.background.iter().flatten();
        jobs.map(|job| job.id.clone()).collect()
    };
    assert_eq!(jobs(&load("background-going", &rows[..4])), ["c1/task-2"]);
    let answer = load("background", &rows);
    assert_eq!(jobs(&answer), [""; 0]);
    assert_eq!(
        fields(&answer, &["kind", "turn"]),
        json!([
            ["user", 1],
            ["command", 1],
            ["assistant", 1],
            ["turn", 1],
            ["assistant", 2],
            ["turn", 2]
        ])
    );
    let items = json(&answer);
    let ran = &items[1];
    assert_eq!(
        json!([ran["background"], ran["output"], ran["exit"], ran["end"]]),
        json!([true, "all", 0, ms(20)])
    );
}

#[test]
fn 插件的钩子说给模型听的_不显示() {
    let mut told = system(1, 2, "x", "");
    told["source"] = "SYSTEM_SDK".into();
    told["content"] = "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\nThe following system message was injected by a SessionStart hook:\nDo this right away.\n\n</SYSTEM_MESSAGE>".into();
    let done = reply(2, 5, json!({ "content": "好了" }));
    let records = load("hook", &[user(0, "跑一下", 1), told, done]);
    assert_eq!(
        fields(&records, &["kind"]),
        json!([["user"], ["assistant"], ["turn"]])
    );
}

#[test]
fn 子代理的回话写进派出去的那一条_带上它做的几步() {
    let log = temp("sub").join("transcript.jsonl");
    let send = json!([{ "name": "send_message", "args": { "Message": "好" } }]);
    write(
        &log,
        &[
            reply(0, 3, json!({ "tool_calls": command("echo sub") })),
            reply(2, 4, json!({ "tool_calls": send })),
        ],
    );
    let born = json!({ "conversationId": "sub-1", "logAbsoluteUri": url(&log) });
    let born =
        format!("Created the following subagent:\n{born:#}\nThe subagent will send you a message.");
    let args = json!({ "Role": "Runner", "TypeName": "self", "Prompt": "跑" });
    let calls = json!([{ "name": "invoke_subagent", "args": args }]);
    let mut entries = vec![
        user(0, "派一个", 1),
        reply(1, 2, json!({ "tool_calls": calls })),
        result(2, 2, 3, &born),
    ];
    let before = json(&load("sub-before", &entries)).swap_remove(1);
    assert_eq!(
        json!([before["status"], before["class"], before["target"]]),
        json!(["running", "agent", "Runner"])
    );
    entries.push(system(3, 5, "sub-1", "跑好了"));
    entries.push(reply(4, 6, json!({ "content": "好" })));
    let answer = load("sub-after", &entries);
    let after = json(&answer).swap_remove(1);
    assert_eq!(
        json!([
            after["status"],
            after["output"],
            after["sub"]["total"],
            after["sub"]["steps"][0]["command"]
        ]),
        json!(["done", "跑好了", 1, "echo sub"])
    );
    assert_eq!(
        fields(&answer, &["kind"]),
        json!([["user"], ["tool"], ["assistant"], ["turn"]])
    );
}

#[test]
fn 回退过的只留后写的_接着读到回退的从头读() {
    let kept = Kept::new(
        "rewind",
        &[
            user(0, "一", 1),
            reply(1, 2, json!({ "content": "1" })),
            user(2, "二", 3),
            reply(3, 4, json!({ "content": "2" })),
        ],
    );
    let one = kept.open();
    let users = json(&one)
        .iter()
        .filter(|item| item["kind"] == "user")
        .count();
    assert_eq!(users, 2);
    let again = [user(2, "贰", 5), reply(3, 6, json!({ "content": "两" }))];
    append(&kept.file, &lines(&again));
    let said = |answer: &Records| -> Vec<String> {
        let texts = json(answer).into_iter();
        texts
            .filter_map(|item| Some(item["text"].as_str()?.to_string()))
            .collect()
    };
    let two = kept.tail(&one);
    assert_eq!(said(&two), ["贰", "两"]);
    assert_eq!(said(&kept.open()), ["一", "1", "贰", "两"]);
}

#[test]
fn 压缩_换模型_规划模式加的字_附的图() {
    let more = |mut entry: Value, text: &str| {
        let content = format!("{}{text}", entry["content"].as_str().unwrap());
        entry["content"] = content.into();
        entry
    };
    let planned = more(
        user(3, "/plan 建一个", 4),
        "\n<SLASH_COMMANDS>\n/plan is a [Slash Command]\n</SLASH_COMMANDS>",
    );
    let mut moved = more(
        user(5, "再来", 6),
        "\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from Gemini Neon (Low) to Gemini Helium (High). No need to comment on this change.\n</USER_SETTINGS_CHANGE>",
    );
    moved["media"] = json!([
        { "mime_type": "image/png", "uri": "file:///work/a.png" },
        { "mime_type": "application/pdf", "uri": "file:///work/a.pdf" },
    ]);
    let compacted = json!({
        "step_index": 1, "type": "CHECKPOINT", "status": "DONE", "created_at": at(3) });
    let answer = load(
        "marks",
        &[
            user(0, "/compact", 1),
            compacted,
            planned,
            reply(4, 5, json!({ "content": "好" })),
            moved,
        ],
    );
    assert_eq!(
        fields(&answer, &["kind", "text", "stop"]),
        json!([
            ["user", "/compact", null],
            ["notice", "对话已压缩", null],
            ["turn", null, "done"],
            ["user", "建一个", null],
            ["assistant", "好", null],
            ["turn", null, "done"],
            ["notice", "模型已切换为 Gemini Helium (High)", null],
            ["user", "再来", null]
        ])
    );
    assert_eq!(
        json(&answer)[7]["images"],
        json!([{ "id": "5#0", "mime": "image/png" }])
    );
}

#[test]
fn 出错的一行按原话归类() {
    let failed = json!({
        "step_index": 1, "type": "ERROR_MESSAGE", "status": "ERROR", "created_at": at(2),
        "error": "Quota limit reached" });
    let answer = load("failed", &[user(0, "跑", 1), failed]);
    let items = json(&answer);
    assert_eq!(items[1]["text"], "Quota limit reached");
    assert_eq!(items[1]["fail"], "limit");
    assert_eq!(items[2]["stop"], "limit");
    assert!(!answer.open_turn);
}

#[test]
fn 太长的输出留末尾_读文件的留开头() {
    assert_eq!(tail("一二三", 2), "…\n二三");
    assert_eq!(
        (tail("二三", 2), tail("", 2)),
        ("二三".into(), String::new())
    );
    assert_eq!(head("一二三", 2), "一二\n…");
    assert_eq!(
        (head("一二", 2), head("", 2)),
        ("一二".into(), String::new())
    );
}

#[test]
fn 子代理自己的对话_派的活当人说的_回派它的话当回答() {
    let mut works = reply(1, 2, json!({}));
    works["tool_calls"] = command("echo hi");
    let mut tells = reply(3, 6, json!({}));
    tells["tool_calls"] = json!([
        { "name": "send_message", "args": { "Message": "改了两处", "Recipient": "up" } },
        { "name": "send_message", "args": { "Message": "你也看看", "Recipient": "peer" } },
    ]);
    let read = load(
        "sub_talk",
        &[
            system(0, 1, "up", "看看改了什么\n第二行"),
            works,
            result(2, 3, 5, "hi"),
            tells,
            result(4, 6, 6, "Message sent to \"up\"."),
            result(5, 6, 6, "Message sent to \"peer\"."),
            system(6, 7, "up", "再看一眼"),
            system(7, 8, "peer", "看过了"),
            reply(8, 9, json!({ "content": "好" })),
        ],
    );
    assert_eq!(
        fields(&read, &["kind", "text", "name", "status"]),
        json!([
            ["user", "看看改了什么\n第二行", null, "done"],
            ["command", null, null, "done"],
            ["assistant", "改了两处", null, "done"],
            ["tool", null, "send_message", "done"],
            ["user", "再看一眼", null, "done"],
            ["notice", "看过了", null, "done"],
            ["assistant", "好", null, "done"],
            ["turn", null, null, "done"]
        ])
    );
}
