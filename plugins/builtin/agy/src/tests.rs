//! 整个插件的：会话、列表、搜索、画面和记录对上。记录的写法照真的 agy 1.6.4。

use super::*;
use fr_plugin::manifest::Group;
use fr_plugin::proto::{Screen, Stop};
use serde_json::Value;

pub fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-agy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 照真实的路径：临时目录在有的电脑上写的是短文件名
    let dir = std::fs::canonicalize(dir).unwrap();
    PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\"))
}

pub fn at(seconds: i64) -> String {
    format!("2026-01-01T00:{:02}:{:02}Z", seconds / 60, seconds % 60)
}

pub fn ms(seconds: u64) -> u64 {
    1_767_225_600_000 + seconds * 1000
}

pub fn user(step: i64, text: &str, seconds: i64) -> Value {
    let at = at(seconds);
    let content = format!(
        "<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: {at}.\n</ADDITIONAL_METADATA>"
    );
    json!({ "step_index": step, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": at, "content": content })
}

pub fn reply(step: i64, seconds: i64, more: Value) -> Value {
    let mut entry = json!({ "step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE",
        "status": "DONE", "created_at": at(seconds), "model": "gemini-4-neon-low",
        "input_tokens": 100, "cache_read_tokens": 900, "output_tokens": 10, "response_id": "r" });
    let more = more.as_object().unwrap().clone();
    entry.as_object_mut().unwrap().extend(more);
    entry
}

pub fn result(step: i64, from: i64, to: i64, text: &str) -> Value {
    let content = format!("Created At: {}\nCompleted At: {}\n{text}", at(from), at(to));
    json!({ "step_index": step, "source": "MODEL", "type": "GENERIC", "status": "DONE",
        "created_at": at(from), "content": content })
}

pub fn system(step: i64, seconds: i64, sender: &str, text: &str) -> Value {
    let at = at(seconds);
    let content = format!(
        "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp={at} sender={sender} priority=MESSAGE_PRIORITY_HIGH content={text}\n</SYSTEM_MESSAGE>"
    );
    json!({ "step_index": step, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
        "created_at": at, "content": content })
}

pub fn command(line: &str) -> Value {
    json!([{ "name": "run_command", "args": {
        "CommandLine": line, "Cwd": "/work/demo", "toolSummary": "Say hi" } }])
}

pub fn lines(entries: &[Value]) -> String {
    entries.iter().map(|entry| format!("{entry}\n")).collect()
}

pub fn write(file: &Path, entries: &[Value]) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, lines(entries)).unwrap();
}

pub fn append(file: &Path, text: &str) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new().append(true).open(file).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// 记录里写位置的样子：`file:///…`。
pub fn url(file: &Path) -> String {
    fr_core::term_link::file_url(&file.to_string_lossy())
}

/// 一屏录下来的画面。
fn screen(name: &str) -> Screen {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../official/plugins/antigravity-agent/samples/1.6.4")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    let sample: Value = serde_json::from_str(&text).unwrap();
    serde_json::from_value(sample["screen"].clone()).unwrap()
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|arg| arg.to_string()).collect()
}

const CWD: &str = if cfg!(windows) {
    r"C:\work\demo"
} else {
    "/work/demo"
};

/// 一套配置，里面存着几个会话。
struct Home {
    config: PathBuf,
    agy: Arc<Agy>,
}

impl Home {
    /// `kept`：会话号、它的记录、最后写的时候（第几秒）。
    fn new(name: &str, kept: &[(&str, &[Value], u64)]) -> Home {
        let config = temp(name);
        let home = Home {
            config,
            agy: Agy::new(),
        };
        let mut history = Vec::new();
        for (id, entries, seconds) in kept {
            let file = home.file(id);
            write(&file, entries);
            let file = std::fs::OpenOptions::new().append(true).open(file).unwrap();
            let when = std::time::UNIX_EPOCH + Duration::from_millis(ms(*seconds));
            file.set_modified(when).unwrap();
            history.push(json!({
                "display": "", "timestamp": 0, "workspace": CWD, "conversationId": id }));
        }
        write(&home.dir().join("history.jsonl"), &history);
        home
    }

    fn dir(&self) -> PathBuf {
        self.config.join("antigravity-cli")
    }

    fn file(&self, id: &str) -> PathBuf {
        let logs = self
            .dir()
            .join("brain")
            .join(id)
            .join(".system_generated/logs");
        // 照插件拼出来的写法
        logs.components()
            .collect::<PathBuf>()
            .join("transcript_full.jsonl")
    }

    fn ctx(&self, more: &[&str]) -> Ctx {
        let config = self.config.to_string_lossy();
        let argv = [&["agy", "--gemini_dir", &*config], more].concat();
        Ctx {
            program: PROGRAM.into(),
            cwd: CWD.into(),
            argv: words(&argv),
            ..Ctx::default()
        }
    }

    /// 起一次运行，回它的 `at`。
    fn open(&self, run: u64, more: &[&str]) -> At {
        let at = At {
            session: "t1".into(),
            run,
            ..At::default()
        };
        let ctx = self.ctx(more);
        let open = SessionOpen {
            at: at.clone(),
            group: Group::Session,
            argv: ctx.argv.clone(),
            ctx,
            pid: None,
            started: 0,
            title: String::new(),
            conversation: None,
            runner: None,
        };
        self.agy.session_open(open).unwrap();
        at
    }

    fn locate(&self, at: &At, id: Option<&str>) -> Located {
        let ask = LocateAsk {
            at: at.clone(),
            conversation: id.map(str::to_string),
            ..LocateAsk::default()
        };
        self.agy.locate(ask).unwrap()
    }

    fn view(&self, at: &At, name: &str) -> View {
        let ask = ViewAsk {
            at: at.clone(),
            screen: screen(name),
        };
        self.agy.view(ask).unwrap()
    }

    fn read(&self, at: &At, after: Option<&Records>) -> Reply<Records> {
        self.agy.records_read(RecordsAsk {
            at: Some(at.clone()),
            mode: match after {
                Some(_) => ReadMode::Tail,
                None => ReadMode::Open,
            },
            r#gen: after.map(|after| after.r#gen.clone()),
            tail: after.map(|after| after.tail.clone()),
            ..RecordsAsk::default()
        })
    }
}

fn said(item: &fr_core::agent::Item) -> &str {
    use fr_core::agent::Body;
    match &item.body {
        Body::User { text, .. } | Body::Assistant { text } | Body::Error { text, .. } => text,
        _ => "",
    }
}

#[test]
fn 认会话_照_kuaid_认出来的_还没认出来的照命令里写的_完全访问的说一声() {
    let home = Home::new("locate", &[("c1", &[user(0, "一", 1)], 1)]);
    let at = home.open(1, &[]);
    assert_eq!(home.locate(&at, None).state, LocateState::Pending);
    let found = home.locate(&at, Some("c1"));
    assert_eq!(found.state, LocateState::Bound);
    assert_eq!(found.conversation.as_deref(), Some("c1"));
    assert_eq!(
        found.records,
        json!({ "file": home.file("c1").to_string_lossy() })
    );
    assert!(found.sure && !found.loose);
    // 还没说第一句话的没有文件
    assert_eq!(home.locate(&at, Some("c2")).records, json!({}));
    let at = home.open(2, &[SKIP, "--conversation", "c1"]);
    let named = home.locate(&at, None);
    assert_eq!(named.conversation.as_deref(), Some("c1"));
    assert!(!named.sure && named.loose);
    let at = home.open(3, &[]);
    assert_eq!(home.locate(&at, Some("../x")).state, LocateState::Pending);
}

#[test]
fn 画面上看到打断_这一轮_还在跑的子代理都停下_记录里再写的比它新() {
    let born = "Created the following subagent:\n{\"conversationId\": \"sub-1\", \"logAbsoluteUri\": \"\"}";
    let calls = json!([{ "name": "invoke_subagent", "args": { "Role": "Runner" } }]);
    let entries = [
        user(0, "派", 1),
        reply(1, 2, json!({ "tool_calls": calls })),
        result(2, 2, 3, born),
    ];
    let home = Home::new("halt", &[("c1", &entries, 3)]);
    let at = home.open(1, &[]);
    // 画面先看到，会话后认出来
    home.view(&at, "interrupted-agents");
    home.locate(&at, Some("c1"));
    let one = home.read(&at, None).unwrap();
    assert!(!one.open_turn);
    let end = &one.items[one.items.len() - 2..];
    assert_eq!(
        (&*end[0].item.id, end[0].item.status),
        ("1.0", fr_core::agent::ItemStatus::Stopped)
    );
    assert_eq!(
        (&*end[1].item.id, end[1].stop),
        ("t1", Some(Stop::Interrupted))
    );
    let rev = end[0].rev;
    append(&home.file("c1"), &lines(&[user(3, "再来", 9)]));
    let two = home.read(&at, Some(&one)).unwrap();
    assert!(
        two.items
            .iter()
            .find(|one| one.item.id == "1.0")
            .unwrap()
            .rev
            > rev
    );
    assert!(two.open_turn);
}

#[test]
fn 打断以后往前翻_旧的那页不补停下() {
    let entries = [
        user(0, "一", 1),
        reply(1, 2, json!({ "content": "好" })),
        user(2, "二", 3),
    ];
    let home = Home::new("older", &[("c1", &entries, 3)]);
    let at = home.open(1, &[]);
    home.locate(&at, Some("c1"));
    let ask = |more: RecordsAsk| {
        let at = Some(at.clone());
        home.agy.records_read(RecordsAsk { at, ..more }).unwrap()
    };
    let last = ask(RecordsAsk {
        limit: 1,
        ..RecordsAsk::default()
    });
    home.view(&at, "interrupted");
    let older = ask(RecordsAsk {
        mode: ReadMode::Before,
        r#gen: Some(last.r#gen),
        head: Some(last.head),
        ..RecordsAsk::default()
    });
    let stops: Vec<_> = older.items.iter().map(|one| one.stop).collect();
    assert_eq!(stops, [None, None, Some(Stop::Done)]);
}

#[test]
fn 画面上看到出错_原话写进这一轮_说了下一句也留着() {
    use fr_core::agent::{Body, Fail};
    let home = Home::new("error", &[("c1", &[user(0, "写", 1)], 1)]);
    let at = home.open(1, &[]);
    home.locate(&at, Some("c1"));
    home.view(&at, "error-network");
    let one = home.read(&at, None).unwrap();
    let ids: Vec<_> = one.items.iter().map(|one| &*one.item.id).collect();
    assert_eq!(ids, ["0", "e1", "t1"]);
    assert!(said(&one.items[1].item).contains("Bad Gateway"));
    let Body::Error { fail, .. } = &one.items[1].item.body else {
        panic!("{:?}", one.items[1]);
    };
    assert_eq!(
        (*fail, one.items[2].stop),
        (Fail::Server, Some(Stop::Error))
    );
    home.view(&at, "idle");
    append(&home.file("c1"), &lines(&[user(2, "再来", 9)]));
    let two = home.read(&at, Some(&one)).unwrap();
    let kept = two.items.iter().find(|one| one.item.id == "e1").unwrap();
    // 记录里只写得出「不知道原因」，两种语言的都换成原话
    let Body::Error { text, text_en, .. } = &kept.item.body else {
        panic!("{kept:?}");
    };
    assert!(text.contains("Bad Gateway") && text_en.is_empty());
}

#[test]
fn 启动时给了完全访问的_状态行写着自动也是完全访问_规划照旧() {
    let home = Home::new("skip", &[]);
    let at = home.open(1, &[SKIP]);
    let mode = |name: &str| home.view(&at, name).status.mode;
    assert_eq!(mode("idle").as_deref(), Some("full"));
    assert_eq!(mode("plan-done").as_deref(), Some("plan"));
}

fn list(home: &Home, cwd: &str, after: Option<String>) -> Sessions {
    let ask = SessionsAsk {
        ctx: Ctx {
            cwd: cwd.into(),
            ..home.ctx(&[])
        },
        limit: 1,
        after,
    };
    home.agy.sessions_list(ask).unwrap()
}

#[test]
fn 列出对话_最近的在前_没说过话的_子代理的不列_凑够一页接着往后() {
    let home = Home::new(
        "list",
        &[
            ("a", &[user(0, "甲", 10)], 10),
            ("b", &[system(0, 20, "x", "子代理的活")], 20),
            ("c", &[user(0, "丙", 30)], 30),
        ],
    );
    let one = list(&home, CWD, None);
    let [session] = &one.sessions[..] else {
        panic!("{one:?}")
    };
    assert_eq!((&*session.title, session.updated), ("丙", ms(30)));
    assert_eq!(session.reference.conversation, "c");
    let two = list(&home, CWD, one.next);
    assert_eq!((&*two.sessions[0].title, two.next), ("甲", None));
    let other = list(&home, &format!("{CWD}-2"), None);
    assert_eq!(other, Sessions::default());
}

#[test]
fn 标题_目录照程序的列表() {
    let home = Home::new(
        "titles",
        &[
            ("a", &[user(0, "甲", 10)], 10),
            ("b", &[user(0, "乙", 20)], 20),
        ],
    );
    // 还没起标题：先用第一句话
    let early = home.open(1, &[]);
    home.locate(&early, Some("a"));
    let one = home.read(&early, None).unwrap();
    assert_eq!(one.info.unwrap().title.as_deref(), Some("甲"));

    let uris = json!([url(Path::new(CWD))]).to_string();
    let make = home.config.join("make.py");
    let code = format!(
        r#"
import sqlite3
db = sqlite3.connect("antigravity-cli/conversation_summaries.db")
db.execute("create table conversation_summaries (conversation_id text primary key, title text, workspace_uris text, non_top_level integer)")
add = lambda *row: db.execute("insert into conversation_summaries values (?, ?, ?, ?)", row)
add("a", "Do A", {uris:?}, 0)
add("b", "Sub", {uris:?}, 1)
db.commit()
"#
    );
    std::fs::write(&make, code).unwrap();
    let bin = if cfg!(windows) { "python" } else { "python3" };
    let mut python = std::process::Command::new(bin);
    let done = python
        .arg("-I")
        .arg(&make)
        .current_dir(&home.config)
        .output();
    let done = done.unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let found = list(&home, CWD, None).sessions;
    let titles: Vec<_> = found.iter().map(|one| &*one.title).collect();
    assert_eq!(titles, ["Do A"]);
    assert!(fr_core::worktree::same_path(
        &found[0].reference.origin.cwd,
        CWD
    ));

    // 读记录时把标题带进会话信息；程序后来又改了名的，再读一次没有新的一条也说
    let at = home.open(2, &[]);
    home.locate(&at, Some("a"));
    let one = home.read(&at, None).unwrap();
    assert_eq!(one.info.unwrap().title.as_deref(), Some("Do A"));
}

#[test]
fn 在存着的全部对话里找字_几套配置存在同一处的只看一遍() {
    let home = Home::new(
        "search",
        &[
            (
                "a",
                &[
                    user(0, "失败要重试", 1),
                    reply(1, 2, json!({ "content": "加了 Retry" })),
                ],
                2,
            ),
            ("b", &[user(0, "看看", 1)], 1),
        ],
    );
    let again = temp("search-again").join("again");
    #[cfg(windows)]
    {
        let mut link = std::process::Command::new("cmd");
        link.args(["/c", "mklink", "/J"])
            .arg(&again)
            .arg(&home.config);
        assert!(link.output().unwrap().status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&home.config, &again).unwrap();
    let ctxs = vec![
        home.ctx(&[]),
        Ctx {
            program: PROGRAM.into(),
            argv: words(&["agy", &format!("--gemini_dir={}", again.display())]),
            ..Ctx::default()
        },
    ];
    let search = |query: &str| {
        let ask = SearchAsk {
            ctxs: ctxs.clone(),
            query: query.into(),
            limit: 10,
            ms: 60000,
            ..SearchAsk::default()
        };
        home.agy.sessions_search(ask).unwrap().sessions
    };
    let found = search("重试");
    let [one] = &found[..] else {
        panic!("{found:?}")
    };
    assert_eq!(
        (&*one.reference.conversation, &*one.title),
        ("a", "失败要重试")
    );
    assert_eq!(one.reference.origin.cwd, CWD);
    assert_eq!(one.hits.len(), 1);
    assert_eq!(one.hits[0].item, "0");
    assert_eq!(search("retry").len(), 1);
    // Go 写的程序把这几个字写成 \u003c
    append(
        &home.file("b"),
        &lines(&[user(1, "a < b", 3)]).replace("a < b", r"a \u003c b"),
    );
    assert_eq!(search("a < b").len(), 1);

    let handoff = |reference: &Ref| {
        home.agy.handoff_path(HandoffAsk {
            reference: reference.clone(),
            ..HandoffAsk::default()
        })
    };
    assert_eq!(
        handoff(&one.reference).unwrap().path,
        home.file("a").to_string_lossy()
    );
    let none = Ref {
        conversation: "没有".into(),
        ..Ref::default()
    };
    assert!(handoff(&none).unwrap_err().is(RpcError::MISSING));
}

#[test]
fn 没在跑的对话照它的那套配置读() {
    let home = Home::new("origin", &[("a", &[user(0, "在另一套里", 1)], 1)]);
    let ask = ConfigAsk {
        ctx: home.ctx(&[]),
        ..ConfigAsk::default()
    };
    let origin = home.agy.config_resolve(ask).unwrap().origin;
    assert_eq!(
        origin,
        Origin {
            config_dir: home.config.to_string_lossy().into(),
            cwd: CWD.into(),
        }
    );
    let ask = RecordsAsk {
        reference: Some(Ref {
            conversation: "a".into(),
            origin,
            ..Ref::default()
        }),
        ..RecordsAsk::default()
    };
    let read = home.agy.records_read(ask).unwrap();
    assert_eq!(said(&read.items[0].item), "在另一套里");
}

#[test]
fn 取一张图() {
    let image = temp("image").join("a b.png");
    std::fs::write(&image, "png").unwrap();
    let mut asked = user(0, "看图", 1);
    asked["media"] = json!([
        { "mime_type": "image/png", "uri": url(&image) },
        { "mime_type": "image/png", "uri": "file:///没有.png" },
    ]);
    let home = Home::new("images", &[("a", &[asked], 1)]);
    let at = home.open(1, &[]);
    home.locate(&at, Some("a"));
    let get = |id: &str| {
        home.agy.records_image(ImageAsk {
            at: Some(at.clone()),
            id: id.into(),
            ..ImageAsk::default()
        })
    };
    let got = get("0#0").unwrap();
    assert_eq!(
        (&*got.mime, got.data),
        ("image/png", fr_core::b64::encode(b"png"))
    );
    for id in ["0#1", "0#2", "../x"] {
        assert!(get(id).unwrap_err().is(RpcError::MISSING), "{id}");
    }
}

#[test]
fn 子代理生成的图摆在派出去的那一条上_从子代理的记录里取() {
    let image = temp("drawn").join("dot.jpg");
    std::fs::write(&image, "jpg").unwrap();
    let draw =
        json!([{ "name": "generate_image", "args": { "ImageName": "dot", "Prompt": "一个圆点" } }]);
    let look = json!([{ "name": "view_file", "args": { "AbsolutePath": "/w/a.png" } }]);
    let media = json!([{ "mime_type": "image/jpeg", "uri": url(&image) }]);
    let mut drawn = result(1, 3, 4, "Generated image is saved at dot.jpg.");
    drawn["media"] = media.clone();
    let mut seen = result(3, 4, 5, "The following is the end");
    seen["media"] = media;
    let sub = [
        reply(0, 3, json!({ "tool_calls": draw })),
        drawn,
        reply(2, 4, json!({ "tool_calls": look })),
        seen,
    ];
    let home = Home::new("drawn-home", &[("a", &[], 1), ("sub-1", &sub, 1)]);
    let born = json!({ "conversationId": "sub-1", "logAbsoluteUri": url(&home.file("sub-1")) });
    let born = format!("Created the following subagent:\n{born:#}\n");
    let calls = json!([{ "name": "invoke_subagent", "args": { "Role": "Image Generator" } }]);
    let main = [
        user(0, "画一个", 1),
        reply(1, 2, json!({ "tool_calls": calls })),
        result(2, 2, 3, &born),
        system(3, 5, "sub-1", "dot.jpg"),
    ];
    std::fs::write(home.file("a"), lines(&main)).unwrap();
    let at = home.open(1, &[]);
    home.locate(&at, Some("a"));
    let read = (home.agy)
        .records_read(RecordsAsk {
            at: Some(at.clone()),
            ..RecordsAsk::default()
        })
        .unwrap();
    let fr_core::agent::Body::Tool { images, sub, .. } = &read.items[1].item.body else {
        panic!("{:?}", read.items[1])
    };
    // 它看过的图不摆，生成的才摆
    let ids: Vec<&str> = images.iter().map(|image| &*image.id).collect();
    assert_eq!(ids, ["sub-1/1#0"]);
    let first = &sub.as_ref().unwrap().steps[0].body;
    assert!(matches!(first, fr_core::agent::Body::Tool { target, .. } if target == "dot"));
    let get = |id: &str| {
        home.agy.records_image(ImageAsk {
            at: Some(at.clone()),
            id: id.into(),
            ..ImageAsk::default()
        })
    };
    assert_eq!(get("sub-1/1#0").unwrap().data, fr_core::b64::encode(b"jpg"));
    for id in ["sub-1/1#1", "../a/1#0", "sub-2/1#0"] {
        assert!(get(id).unwrap_err().is(RpcError::MISSING), "{id}");
    }
}

#[test]
fn 在同一个终端里退出再启动_上一次的关闭晚到_不动新的() {
    let home = Home::new(
        "again",
        &[
            ("one", &[user(0, "第一次", 1)], 1),
            ("two", &[user(0, "第二次", 2)], 2),
        ],
    );
    let start = |run: u64, id: &str| {
        let at = home.open(run, &[]);
        home.locate(&at, Some(id));
        at
    };
    let close = |at: &At| {
        home.agy.session_close(SessionClose {
            at: at.clone(),
            group: Group::Session,
        });
    };
    let text = |at: &At| {
        home.read(at, None)
            .map(|read| said(&read.items[0].item).to_string())
    };
    let one = start(1, "one");
    assert_eq!(text(&one).unwrap(), "第一次");
    let two = start(2, "two");
    close(&one);
    assert_eq!(text(&two).unwrap(), "第二次");
    assert!(text(&one).unwrap_err().is(RpcError::STALE));
    close(&two);
    assert!(text(&two).unwrap_err().is(RpcError::STALE));
}
