//! 在各家存着的全部对话里找字（`kuai session search`）：自带的三家照它们存的样子写几份，`pi`、`codebuddy`
//! 是装上的插件。

use super::*;

const CLAUDE: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const OTHER: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const CODEX: &str = "bbbbbbbb-0000-7000-8000-000000000001";

/// OpenCode 的库，只留用得上的列。
const STORE: &str = r#"
import json, sqlite3
db = sqlite3.connect("opencode.db")
db.executescript("""
create table session_v2 (id text primary key, parent_id text, directory text not null, title text, time_updated integer not null);
create index a on session_v2 (parent_id, time_updated);
create table session_message (id text primary key, session_id text not null, type text not null, seq integer not null, data text not null);
create unique index b on session_message (session_id, seq);
create table session_part (message_id text not null, session_id text not null, ordinal integer not null, type text not null, data text not null);
create index c on session_part (session_id, message_id, ordinal);
insert into session_v2 values ('ses_1', null, '/work/shop', '下单接口', 1700000000000);
insert into session_message values ('msg_1', 'ses_1', 'user', 1, '{"text": "下单失败要重试吗"}');
insert into session_message values ('msg_2', 'ses_1', 'assistant', 2, '{"content": []}');
insert into session_part values ('msg_2', 'ses_1', 0, 'text', '{"text": "要，Retry 两次"}');
""")
db.commit()
"#;

fn lines(rows: &[Value]) -> String {
    rows.iter().map(|row| format!("{row}\n")).collect()
}

/// 写一份记录，最近一次写是 `days` 天前。
fn old(home: &Home, path: &str, rows: &[Value], days: u64) {
    let file = home.write(path, &lines(rows));
    let at = std::time::SystemTime::now() - Duration::from_secs(days * 86_400);
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(at).unwrap();
}

fn claude(cwd: &str, said: &str) -> [Value; 2] {
    let row = |id: &str, parent: Value, kind: &str, content: Value| {
        json!({"type": kind, "uuid": id, "parentUuid": parent, "cwd": cwd, "version": "2.1.350",
            "message": {"role": kind, "content": content}})
    };
    [
        row("u1", json!(null), "user", json!(said)),
        row(
            "a1",
            json!("u1"),
            "assistant",
            json!([{"type": "text", "text": "好"}]),
        ),
    ]
}

#[test]
fn 搜对话() {
    let Some(mut pi) = Pi::new() else { return };
    // 主目录、数据目录都换成测试的：不看这台机器上真的对话
    let own = pi.home.dir.to_string_lossy().into_owned();
    for name in ["USERPROFILE", "HOME"] {
        pi.home.env.push((name.into(), own.clone()));
    }
    let data = pi.home.dir.join("data");
    let data = data.to_string_lossy().into_owned();
    pi.home.env.push(("XDG_DATA_HOME".into(), data));
    pi.home.stop();
    let home = &pi.home;
    old(
        home,
        &format!(".claude/projects/-work-shop/{CLAUDE}.jsonl"),
        &claude("/work/shop", "登录失败要重试"),
        1,
    );
    // 另一套配置：对话连到同一处；再一套是分开的
    std::fs::create_dir_all(home.dir.join(".claude-same")).unwrap();
    let (from, to) = (".claude/projects", ".claude-same/projects");
    #[cfg(windows)]
    {
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(home.dir.join(to).components().collect::<PathBuf>())
            .arg(home.dir.join(from).components().collect::<PathBuf>())
            .output();
        assert!(made.unwrap().status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.dir.join(from), home.dir.join(to)).unwrap();
    old(
        home,
        &format!(".claude-work/projects/-work-shop/{OTHER}.jsonl"),
        &claude("/work/shop", "支付也重试"),
        3,
    );
    let head = |source: &str| {
        json!({"timestamp": "2026-12-01T09:00:00.000Z", "type": "session_meta", "payload": {
            "id": CODEX, "cwd": "/work/shop", "source": source, "cli_version": "0.179.0",
            "timestamp": "2026-12-01T09:00:00.000Z"}})
    };
    let item = |kind: &str, id: &str, text: &str| {
        json!({"timestamp": "2026-12-01T09:00:01.000Z", "type": "event_msg", "payload": {
            "type": "item_completed", "item": {"type": kind, "id": id,
                "content": [{"type": "text", "text": text}]}}})
    };
    let talk = [
        item("UserMessage", "u1", "看看日志"),
        item("AgentMessage", "a1", "日志里一直在重试"),
    ];
    let rollout =
        |id: &str| format!(".codex/sessions/2026/12/01/rollout-2026-12-01T09-00-00-{id}.jsonl");
    // 它的时刻不早于文件建的时刻，写成今天的
    old(
        home,
        &rollout(CODEX),
        &[&[head("cli")], &talk[..]].concat(),
        0,
    );
    // `codex exec` 开的不列
    let exec = CODEX.replace("0001", "0002");
    old(
        home,
        &rollout(&exec),
        &[&[head("exec")], &talk[..]].concat(),
        2,
    );
    std::fs::create_dir_all(home.dir.join("data/opencode")).unwrap();
    if python(&home.dir.join("data/opencode"), STORE).is_none() {
        return;
    }
    let said = |id: &str, role: &str, kind: &str, text: &str| {
        json!({"id": id, "timestamp": 1_700_000_000_000u64, "type": "message", "role": role, "cwd": "/work/shop",
            "content": [{"type": kind, "text": text}]})
    };
    old(
        home,
        ".codebuddy/projects/work-shop/s1.jsonl",
        &[said("u1", "user", "input_text", "重试按钮放哪")],
        4,
    );
    home.add("codebuddy");
    for (name, dir) in [("same", "~/.claude-same"), ("work", "~/.claude-work")] {
        let args = [
            "preset",
            "add",
            "--name",
            name,
            "--command",
            "claude",
            "--home",
            dir,
        ];
        home.kuai(&args);
    }
    // 正开着的、归档了的
    let open = pi.open("one", json!({}));
    pi.send(&open, "开着的也要重试");
    pi.said(&open, "收到：开着的");
    // 另一个目录：两个对话在同一处时，忙起来会一时认不准哪个终端连着哪个
    let elsewhere = home.dir.join("code2");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let closed = pi.open("two", json!({ "cwd": elsewhere }));
    pi.send(&closed, "归档的重试");
    pi.said(&closed, "收到：归档的");
    let archive = home.archive(&closed);

    let found = home.json(&["session", "search", "重试"]);
    let talks = found["talks"].as_array().unwrap();
    let of = |talk: &Value| {
        let role = |hit: &Value| {
            format!(
                "{}:{}",
                hit["role"].as_str().unwrap(),
                hit["text"].as_str().unwrap()
            )
        };
        let hits: Vec<String> = (talk["hits"].as_array().unwrap().iter())
            .map(role)
            .collect();
        (
            talk["program"].as_str().unwrap().to_string(),
            hits.join("|"),
        )
    };
    let all: Vec<_> = talks.iter().map(of).collect();
    let own = |program: &str, hits: &str| (program.to_string(), hits.to_string());
    assert_eq!(
        all,
        [
            own("pi-agent/pi", "user:归档的重试|assistant:收到：归档的重试"),
            own(
                "pi-agent/pi",
                "user:开着的也要重试|assistant:收到：开着的也要重试"
            ),
            own("codex", "assistant:日志里一直在重试"),
            own("claude", "user:登录失败要重试"),
            own("claude", "user:支付也重试"),
            own("codebuddy", "user:重试按钮放哪"),
            own("opencode", "user:下单失败要重试吗"),
        ],
        "{found}"
    );
    assert!(
        found["failed"].is_null() && found["cursor"].is_null(),
        "{found}"
    );
    // 点了它做什么：归档的继续那条归档，开着的切过去，别的照用同一套配置的预设开
    assert_eq!(talks[0]["archive"], json!(archive));
    assert_eq!(talks[1]["session"], json!(open));
    assert_eq!(
        (&talks[3]["conversation"], &talks[3]["cwd"]),
        (&json!(CLAUDE), &json!("/work/shop"))
    );
    assert!(
        talks[3]["start"]["command"]
            .as_str()
            .unwrap()
            .starts_with("claude"),
        "{found}"
    );
    assert_eq!(talks[4]["start"]["name"], "work");
    assert_eq!(talks[5]["start"]["command"], "codebuddy");
    assert_eq!(talks[6]["title"], "下单接口");
    // 引用原样带给 `chat.read` 就看得到
    let read = home.api("chat.read", json!({ "ref": talks[2]["ref"] }));
    assert_eq!(read["items"][1]["text"], "日志里一直在重试");

    // 只搜一家；英文不分大小写
    let ids = |args: &[&str]| home.kuai(&[&["session", "search", "-q"], args].concat());
    assert_eq!(ids(&["重试", "--program", "codex"]), CODEX);
    assert_eq!(ids(&["rETRY"]), "ses_1");
    assert_eq!(ids(&["重试", "--program", "claude", "-n", "1"]), CLAUDE);
    let none = home.fails(&["session", "search", "重试", "--program", "nobody"]);
    assert!(none.contains("无法搜索 nobody 的对话"), "{none}");
    // 一页一页要：不漏不重，同一页再要一次的照给
    let mut ask = json!({ "query": "重试", "limit": 2 });
    let mut paged = Vec::new();
    loop {
        let page = home.api("session.search", ask.clone());
        if !ask["cursor"].is_null() {
            let again = home.api("session.search", ask.clone());
            assert_eq!(again["talks"], page["talks"]);
        }
        paged.extend(page["talks"].as_array().unwrap().iter().map(of));
        ask["cursor"] = page["cursor"].clone();
        if ask["cursor"].is_null() {
            break;
        }
    }
    assert_eq!(paged, all);
    // 常驻进程重起过：从给到的地方接着搜
    let first = home.api("session.search", json!({ "query": "重试", "limit": 3 }));
    home.kuai(&["daemon", "restart", "--yes"]);
    let rest = json!({ "query": "重试", "cursor": first["cursor"] });
    let rest = home.api("session.search", rest);
    assert_eq!(
        rest["talks"]
            .as_array()
            .unwrap()
            .iter()
            .map(of)
            .collect::<Vec<_>>(),
        all[3..]
    );

    // 一家坏了不耽误别家
    home.write("data/opencode/opencode.db", "坏的");
    let (ok, out, err) = home.run(&["session", "search", "重试"]);
    assert!(
        ok && out.contains("> 登录失败要重试") && !out.contains("下单接口"),
        "{out}"
    );
    assert!(
        err.contains("无法搜索 OpenCode 的对话：读不了这一版 OpenCode 的库"),
        "{err}"
    );
}
