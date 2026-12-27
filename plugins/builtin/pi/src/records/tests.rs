use fr_plugin::proto::{At, ReadMode, Records, RecordsAsk};
use fr_plugin::serve::Reply;
use serde_json::json;

use super::*;
use crate::tests::{
    append, asked, assistant, at, failed, fresh, ms, redo, result, say, tool, user, write,
};

fn read(books: &Books, file: &Path, after: Option<&Records>, stopped: bool) -> Records {
    let ask = RecordsAsk {
        at: Some(At::default()),
        mode: match after {
            Some(_) => ReadMode::Tail,
            None => ReadMode::Open,
        },
        r#gen: after.map(|after| after.r#gen.clone()),
        tail: after.map(|after| after.tail.clone()),
        ..RecordsAsk::default()
    };
    let answer: Reply<Records> = books.read(Some(file), &ask, stopped);
    answer.unwrap()
}

/// 从头读一遍，写成 JSON。
fn whole(file: &Path) -> Vec<Value> {
    shown(&read(&Books::default(), file, None, true))
}

fn shown(records: &Records) -> Vec<Value> {
    records.items.iter().map(|item| json!(item)).collect()
}

/// 各条的这几样。
fn pick(items: &[Value], names: &[&str]) -> Value {
    let one =
        |item: &Value| -> Vec<Value> { names.iter().map(|name| item[name].clone()).collect() };
    json!(items.iter().map(one).collect::<Vec<_>>())
}

const BASH: &str = "bash";

#[test]
fn 一轮里的思考_调用_结果_回答_往后追只给变了的() {
    let bash = tool("c1", BASH, json!({ "command": "echo hi" }));
    let file = fresh(
        "turn",
        &[
            json!({ "type": "model_change", "id": "m1", "parentId": null, "timestamp": at(0),
                "provider": "acme", "modelId": "big" }),
            json!({ "type": "thinking_level_change", "id": "m2", "parentId": "m1",
                "timestamp": at(0), "thinkingLevel": "low" }),
            user("u1", "m2", "跑一下", 1),
            assistant(
                "a1",
                "u1",
                json!([{ "type": "thinking", "thinking": "想一想" }, bash]),
                "toolUse",
                2,
            ),
        ],
    );
    let books = Books::default();
    let first = read(&books, &file, None, false);
    let kinds = pick(&shown(&first), &["kind", "status"]);
    assert_eq!(
        kinds,
        json!([
            ["user", "done"],
            ["reasoning", "done"],
            ["command", "running"]
        ])
    );
    let info = first.info.as_ref().unwrap();
    assert!(first.open_turn);
    assert_eq!(info.model.as_deref(), Some("acme/big"));
    assert_eq!(info.effort.as_deref(), Some("low"));

    // 结果和回答写进来：调用那一条改了（修订号加一），多出回答和一轮结束
    append(
        &file,
        &[
            result("r1", "a1", "c1", "hi\n", false, 3),
            say("a2", "r1", "好了", 4),
        ],
    );
    let more = read(&books, &file, Some(&first), false);
    let items = shown(&more);
    assert_eq!(
        pick(&items, &["kind", "rev"]),
        json!([["command", 2], ["assistant", 1], ["turn", 1]])
    );
    assert_eq!(
        pick(&items[..1], &["output", "status"]),
        json!([["hi\n", "done"]])
    );
    assert_eq!(pick(&items[2..], &["stop", "ms"]), json!([["done", 3000]]));
    assert!(!more.open_turn);
}

#[test]
fn 打断的这一轮里没等到结果的调用算停下了() {
    let call = |id: &str| tool(id, BASH, json!({ "command": "sleep 9" }));
    let file = fresh(
        "halted",
        &[
            user("u1", "", "跑一下", 1),
            assistant("a1", "u1", json!([call("c1"), call("c2")]), "toolUse", 2),
            result("r1", "a1", "c1", "", false, 3),
        ],
    );
    let books = Books::default();
    let first = shown(&read(&books, &file, None, false));
    assert_eq!(
        pick(&first, &["status"]),
        json!([["done"], ["done"], ["running"]])
    );
    append(&file, &[user("u2", "r1", "算了", 4)]);
    let items = shown(&read(&books, &file, None, false));
    assert_eq!(
        pick(&items, &["kind", "status"]),
        json!([
            ["user", "done"],
            ["command", "done"],
            ["command", "stopped"],
            ["turn", "done"],
            ["user", "done"]
        ])
    );
    assert_eq!(items[3]["stop"], "interrupted");
}

#[test]
fn 改了哪几行_末尾的换行不另算一行() {
    let write = json!({ "path": "a.txt", "content": "一\n二\n" });
    let edit = json!({ "path": "a.txt", "edits": [{ "oldText": "二\n", "newText": "" }] });
    let calls = json!([tool("c1", "write", write), tool("c2", "edit", edit)]);
    let file = fresh(
        "lines",
        &[
            user("u1", "", "写", 1),
            assistant("a1", "u1", calls, "toolUse", 2),
        ],
    );
    let items = whole(&file);
    let files: Vec<Value> = (items.iter().filter(|item| item["kind"] == "edit"))
        .map(|item| {
            let one = &item["files"][0];
            json!([one["hunks"][0]["lines"], one["added"], one["removed"]])
        })
        .collect();
    assert_eq!(
        json!(files),
        json!([[["+一", "+二"], 2, 0], [["-二"], 0, 1]])
    );
}

#[test]
fn 记录里的图_人附的_读出来的_要看时再取() {
    let picture = |data: &str| json!({ "type": "image", "data": data, "mimeType": "image/png" });
    let mut asked = user("u1", "", "", 1);
    asked["message"]["content"] =
        json!([{ "type": "text", "text": "看这两张" }, picture("AAAA"), picture("BBBB")]);
    let mut shot = result("r1", "a1", "c1", "Read image file [image/png]", false, 3);
    let content = shot["message"]["content"].as_array_mut().unwrap();
    content.push(picture("CCCC"));
    let call = tool("c1", "read", json!({ "path": "shot.png" }));
    let file = fresh(
        "images",
        &[
            asked,
            assistant("a1", "u1", json!([call]), "toolUse", 2),
            shot,
            say("a2", "r1", "看到了", 4),
        ],
    );
    let png = |id: &str| json!({ "id": id, "mime": "image/png" });
    let images = json!([
        [[png("u1#0"), png("u1#1")]],
        [[png("r1#0")]],
        [null],
        [null]
    ]);
    assert_eq!(pick(&whole(&file), &["images"]), images);
    let data = |id: &str| image(&file, id).map(|image| (image.mime, image.data));
    let png = |data: &str| Some(("image/png".to_string(), data.to_string()));
    assert_eq!(data("u1#1"), png("BBBB"));
    assert_eq!(data("r1#0"), png("CCCC"));
    for none in ["u1#2", "u1", "zz#0", "a2#0"] {
        assert_eq!(data(none), None, "{none}");
    }
}

#[test]
fn 回到前面另起一支_换一代() {
    let file = fresh(
        "branch",
        &[
            user("u1", "", "第一句", 1),
            say("a1", "u1", "甲", 2),
            user("u2", "a1", "第二句", 3),
        ],
    );
    let books = Books::default();
    let first = read(&books, &file, None, false);
    assert_eq!(first.items.len(), 4);
    // 新的一条接在第一轮的回答下面：现在这一支不带「第二句」
    append(&file, &[user("u3", "a1", "换个问法", 4)]);
    let stale = read(&books, &file, Some(&first), false);
    assert_ne!(stale.r#gen, first.r#gen);
    assert!(stale.items.is_empty());
    let items = shown(&read(&books, &file, None, false));
    assert_eq!(asked(&items), ["第一句", "换个问法"]);
    // 接着往下写
    append(&file, &[say("a3", "u3", "乙", 5)]);
    let items = shown(&read(&books, &file, None, false));
    assert_eq!((asked(&items).len(), items.len()), (2, 6));
}

#[test]
fn 标题_第一句话_附着大图的也读得到() {
    let file = fresh("title", &[]);
    assert_eq!(title(&file), "");
    let mut one = user("u1", "", "", 1);
    one["message"]["content"] = json!([
        { "type": "image", "data": "A".repeat(300_000), "mimeType": "image/png" },
        { "type": "text", "text": "看这张\n第二行" }
    ]);
    append(&file, &[one]);
    assert_eq!(title(&file), "看这张");
}

#[test]
fn 在命令运行时按了停止_记成出错的也是停止() {
    let entries = [
        user("u1", "", "跑一下", 1),
        failed("a1", "u1", "This operation was aborted", 2),
    ];
    let stopped = read(&Books::default(), &fresh("aborted", &entries), None, false);
    assert_eq!(
        pick(&shown(&stopped), &["kind", "stop"]),
        json!([["user", null], ["turn", "interrupted"]])
    );
    assert!(!stopped.open_turn);
}

#[test]
fn 出错后自己重试_只写最后一次_带着试过几次() {
    let error = "Anthropic API error (529): Overloaded";
    let file = fresh(
        "retry",
        &[
            user("u1", "", "跑一下", 1),
            failed("a1", "u1", error, 2),
            redo("e1", "a1", "a1", 2),
            failed("a2", "e1", error, 5),
            redo("e2", "a2", "a2", 5),
        ],
    );
    let books = Books::default();
    // 等着再试：这一轮没完
    let waiting = read(&books, &file, None, false);
    assert_eq!(pick(&shown(&waiting), &["kind"]), json!([["user"]]));
    assert!(waiting.open_turn);
    // 又不行，不再试了
    append(&file, &[failed("a3", "e2", error, 9)]);
    let over = read(&books, &file, Some(&waiting), false);
    assert_eq!(
        pick(
            &shown(&over),
            &["kind", "text", "fail", "retries", "stop", "ms"]
        ),
        json!([
            ["error", error, "overloaded", 2, null, null],
            ["turn", null, null, null, "error", 8000]
        ])
    );
    assert_eq!((over.open_turn, &over.r#gen), (false, &waiting.r#gen));
    // 再说一句，次数从头数
    append(
        &file,
        &[
            user("u2", "a3", "再来", 20),
            failed("a4", "u2", "401 Unauthorized", 21),
        ],
    );
    let more = read(&books, &file, Some(&over), false);
    assert_eq!(
        pick(&shown(&more), &["kind", "fail", "retries", "stop"]),
        json!([
            ["user", null, null, null],
            ["error", "auth", null, null],
            ["turn", null, null, "auth"]
        ])
    );
}

#[test]
fn 重试成了的前面几次不写_等着再试时按了停止的写那次出错() {
    let start = [
        user("u1", "", "跑一下", 1),
        failed("a1", "u1", "fetch failed", 2),
        redo("e1", "a1", "a1", 2),
    ];
    let books = Books::default();
    let (made, left) = (fresh("made", &start), fresh("left", &start));
    let (one, two) = (
        read(&books, &made, None, false),
        read(&books, &left, None, false),
    );
    append(&made, &[say("a2", "e1", "好了", 5)]);
    let over = read(&books, &made, Some(&one), false);
    assert_eq!(
        pick(&shown(&over), &["kind", "stop"]),
        json!([["assistant", null], ["turn", "done"]])
    );
    assert_eq!(over.r#gen, one.r#gen);
    // 停在输入框上一阵了，记录里再没有别的
    let stopped = read(&books, &left, Some(&two), true);
    assert_eq!(
        pick(&shown(&stopped), &["kind", "fail", "stop"]),
        json!([["error", "network", null], ["turn", null, "error"]])
    );
    assert!(!stopped.open_turn);
    // 没停稳就当停了的：接着答了，从头再读一遍，那次出错不留
    append(&left, &[say("a2", "e1", "好了", 6)]);
    read(&books, &left, Some(&stopped), false);
    let items = shown(&read(&books, &left, None, false));
    assert_eq!(
        pick(&items, &["kind"]),
        json!([["user"], ["assistant"], ["turn"]])
    );
}

/// 去掉那次回答写得晚：中间隔着别的（调用的结果、扩展记的用量），已经当成末尾放进去了。
#[test]
fn 隔着别的才说要再来的_从头读也认得() {
    let call = tool("c1", BASH, json!({ "command": "ls" }));
    let mut broken = failed("a1", "u1", "fetch failed", 2);
    broken["message"]["content"] = json!([call]);
    let file = fresh(
        "late-redo",
        &[
            user("u1", "", "跑一下", 1),
            broken,
            result("r1", "a1", "c1", "skipped", true, 2),
            redo("e1", "r1", "a1", 2),
            redo("e2", "e1", "r1", 2),
            say("a2", "e2", "好了", 5),
        ],
    );
    let items = whole(&file);
    assert_eq!(
        pick(&items, &["kind"]),
        json!([["user"], ["assistant"], ["turn"]])
    );
}

#[test]
fn 出错归类() {
    let kinds = [
        ("Anthropic API error (529): Overloaded", "overloaded"),
        (
            r#"429 {"error":{"message":"Too many requests"}}"#,
            "rate_limited",
        ),
        (
            "You have hit your ChatGPT usage limit (plus plan). Try again in ~50 min.",
            "limit",
        ),
        ("401 Incorrect API key provided", "auth"),
        (
            "prompt is too long: 210000 tokens > 200000 maximum",
            "context_full",
        ),
        ("getaddrinfo ENOTFOUND api.example.com", "network"),
        ("500 Internal server error", "server"),
        ("Something odd", ""),
    ];
    for (nth, (text, fail)) in kinds.into_iter().enumerate() {
        let entries = [user("u1", "", "跑一下", 1), failed("a1", "u1", text, 2)];
        let error = &whole(&fresh(&format!("kind-{nth}"), &entries))[1];
        assert_eq!(
            (&error["kind"], &error["text"]),
            (&json!("error"), &json!(text))
        );
        assert_eq!(error["fail"].as_str().unwrap_or_default(), fail, "{text}");
        // 写着多久以后再试的
        let resets = (fail == "limit").then(|| ms(2) / 1000 + 50 * 60);
        assert_eq!(error["resets"].as_u64(), resets, "{text}");
    }
}

#[test]
fn 干活时插的话算同一轮_答完了才轮到的另起一轮() {
    let call = tool("c1", BASH, json!({ "command": "sleep 9" }));
    let file = fresh(
        "steer",
        &[
            user("u1", "", "跑一下", 1),
            assistant("a1", "u1", json!([call]), "toolUse", 2),
            result("r1", "a1", "c1", "", false, 3),
            user("u2", "r1", "顺便看看这个", 4),
            say("a2", "u2", "都看了", 5),
            user("u3", "a2", "还有", 6),
            say("a3", "u3", "好", 7),
        ],
    );
    let records = read(&Books::default(), &file, None, false);
    assert_eq!(
        pick(&shown(&records), &["kind", "turn"]),
        json!([
            ["user", 1],
            ["command", 1],
            ["user", 1],
            ["assistant", 1],
            ["turn", 1],
            ["user", 2],
            ["assistant", 2],
            ["turn", 2]
        ])
    );
    assert_eq!(records.info.unwrap().turn, 2);
}

#[test]
fn 人用感叹号运行的命令_命令的退出码() {
    let bash = |id: &str, parent: &str, more: Value, seconds: u64| {
        let mut entry = user(id, parent, "", seconds);
        entry["message"] = json!({ "role": "bashExecution", "command": "npm test", "output": "" });
        let more = more.as_object().unwrap().clone();
        entry["message"].as_object_mut().unwrap().extend(more);
        entry
    };
    let call = |id: &str, parent: &str, name: &str, seconds: u64| {
        let one = tool(&format!("c-{id}"), name, json!({ "command": "npm test" }));
        assistant(id, parent, json!([one]), "toolUse", seconds)
    };
    let back = |id: &str, parent: &str, text: &str, failed: bool, seconds: u64| {
        result(id, parent, &format!("c-{parent}"), text, failed, seconds)
    };
    let file = fresh(
        "bash",
        &[
            bash("b1", "", json!({ "output": "ok\n", "exitCode": 0 }), 1),
            bash("b2", "b1", json!({ "output": "bad\n", "exitCode": 3 }), 2),
            bash(
                "b3",
                "b2",
                json!({ "cancelled": true, "excludeFromContext": true }),
                3,
            ),
            user("u1", "b3", "跑一下", 4),
            call("a1", "u1", BASH, 5),
            back(
                "r1",
                "a1",
                "one failed\n\nCommand exited with code 3",
                true,
                6,
            ),
            call("a2", "r1", BASH, 7),
            back("r2", "a2", "(no output)", false, 8),
            call("a3", "r2", BASH, 9),
            back("r3", "a3", "half\n\nCommand aborted", true, 10),
            call("a4", "r3", "powershell", 11),
            back("r4", "a4", "Command timed out after 5 seconds", true, 12),
        ],
    );
    let items = whole(&file);
    let of = |kind: &str| -> Vec<Value> {
        (items.iter().filter(|item| item["kind"] == kind).cloned()).collect()
    };
    assert_eq!(
        pick(&of("command"), &["turn", "status", "exit", "output"]),
        json!([
            [1, "done", 0, "ok\n"],
            [2, "failed", 3, "bad\n"],
            [3, "stopped", null, ""],
            [4, "failed", 3, "one failed"],
            [4, "done", 0, ""],
            [4, "stopped", null, "half\n\nCommand aborted"],
            [4, "failed", null, "Command timed out after 5 seconds"]
        ])
    );
    assert_eq!(pick(&of("turn"), &["turn"]), json!([[1], [2], [3]]));
    // 敲的那句也写出来，两个感叹号的是不交给模型的
    assert_eq!(
        asked(&items),
        ["!npm test", "!npm test", "!!npm test", "跑一下"]
    );
}

#[test]
fn 改文件照结果里的补丁写行号_读了哪几行_mcp_的工具() {
    let patch = "--- a.txt\n+++ a.txt\n@@ -9,3 +9,3 @@\n 九\n-十\n+拾\n 十一\n@@ -40 +40 @@\n-末\n+尾\n\\ No newline at end of file\n";
    let mut edited = result(
        "r1",
        "a1",
        "c1",
        "Successfully replaced 2 block(s)",
        false,
        3,
    );
    edited["message"]["details"] = json!({ "patch": patch });
    let edits = json!([{ "oldText": "十", "newText": "拾" }, { "oldText": "末", "newText": "尾" }]);
    let calls = json!([
        tool("c1", "edit", json!({ "path": "a.txt", "edits": edits })),
        tool(
            "c2",
            "read",
            json!({ "path": "a.txt", "offset": 10, "limit": 50 })
        ),
        tool("c3", "read", json!({ "path": "a.txt", "offset": 10 })),
        tool("c4", "read", json!({ "path": "a.txt" })),
        tool(
            "c5",
            "mcp__issue_tracker__list_items",
            json!({ "state": "open" })
        ),
        tool("c6", "find", json!({ "pattern": "*.rs", "path": "src" })),
        tool("c7", "ls", json!({ "path": "src" })),
        tool("c8", "grep", json!({ "pattern": "TODO", "path": "src" })),
    ]);
    let file = fresh(
        "tools",
        &[
            user("u1", "", "改一下", 1),
            assistant("a1", "u1", calls, "toolUse", 2),
            edited,
        ],
    );
    let items = whole(&file);
    assert_eq!(items[1]["output"].as_str().unwrap_or_default(), "");
    let one = &items[1]["files"][0];
    assert_eq!(
        json!([one["path"], one["op"], one["added"], one["removed"]]),
        json!(["a.txt", "update", 2, 2])
    );
    assert_eq!(
        one["hunks"],
        json!([
            { "old_start": 9, "new_start": 9, "lines": [" 九", "-十", "+拾", " 十一"] },
            { "old_start": 40, "new_start": 40, "lines": ["-末", "+尾"] }
        ])
    );
    assert_eq!(
        pick(&items[2..], &["class", "target", "detail"]),
        json!([
            ["read", "a.txt", "10-59"],
            ["read", "a.txt", "10-"],
            ["read", "a.txt", null],
            ["mcp", "issue_tracker · list_items", null],
            ["list", "*.rs", "src"],
            ["list", "src", null],
            ["search", "TODO", "src"]
        ])
    );
    assert_eq!(items[5]["input"], "{\n  \"state\": \"open\"\n}");
}

#[test]
fn 起了名字的用名字_用了技能的写成敲进去的样子() {
    let skill = "<skill name=\"code-review\" location=\"/s/code-review/SKILL.md\">\nReferences are relative to /s/code-review.\n\n# Review\n</skill>";
    let more = format!("{skill}\n\n看看登录\n第二行");
    let file = fresh(
        "names",
        &[user("u1", "", &more, 1), say("a1", "u1", "好", 2)],
    );
    let books = Books::default();
    let first = read(&books, &file, None, false);
    let short = "/skill:code-review 看看登录";
    assert_eq!(asked(&shown(&first)), [format!("{short}\n第二行")]);
    assert_eq!(
        (title(&file), said(&file, 1)),
        (short.into(), vec![short.into()])
    );
    // 没起名字的，标题是第一句话
    assert_eq!(first.info.as_ref().unwrap().title.as_deref(), Some(short));
    let named = |id: &str, parent: &str, name: &str| {
        json!({ "type": "session_info", "id": id, "parentId": parent, "timestamp": at(3),
            "name": name })
    };
    append(&file, &[named("n1", "a1", " 登录那件事 ")]);
    let more = read(&books, &file, Some(&first), false);
    assert_eq!(title(&file), "登录那件事");
    assert_eq!(
        more.info.as_ref().unwrap().title.as_deref(),
        Some("登录那件事")
    );
    assert!(more.items.is_empty());
    // 名字去掉了
    append(&file, &[named("n2", "n1", "")]);
    assert_eq!(title(&file), short);
    let cleared = read(&books, &file, Some(&more), false);
    assert_eq!(cleared.info.unwrap().title.as_deref(), Some(short));
    // 后面没有写别的
    assert_eq!(said_in(&json!(skill)), "/skill:code-review");
}

#[test]
fn 没写完的一行下次再读_文件重写过的从头读() {
    let file = write(
        &crate::tests::temp("half"),
        "s1",
        "/work/demo",
        ms(0),
        &[user("u1", "", "一", 1)],
    );
    let books = Books::default();
    let first = read(&books, &file, None, false);
    let line = say("a1", "u1", "好", 2).to_string();
    let (head, tail) = line.split_at(line.len() / 2 - line.len() / 2 % 2);
    let put = |text: &str| {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    put(head);
    assert!(read(&books, &file, Some(&first), false).items.is_empty());
    put(&format!("{tail}\n"));
    assert_eq!(read(&books, &file, Some(&first), false).items.len(), 2);
    std::fs::write(&file, format!("{}\n", user("u9", "", "全换了", 1))).unwrap();
    let again = read(&books, &file, None, false);
    assert_ne!(again.r#gen, first.r#gen);
    assert_eq!(asked(&shown(&again)), ["全换了"]);
}
