use std::io::Write as _;
use std::path::PathBuf;

use fr_core::agent::{Body, Event, State, Status};
use fr_core::protocol::TermOpen;
use serde_json::json;

use super::*;
use crate::term::Caller;
use crate::term::tests::{Fake, Inbox, fake_registry, mailbox};

const RULE: &str = "────────────────────────────────────────────────────────────";
const FIRST: &str = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
const SECOND: &str = "0f0f0f0f-7bc2-40fc-9210-a4de57fa9f5e";
const PID: u32 = 4321;

/// 一个假终端，里面「跑着」Claude Code：它的配置目录是个临时目录，登记文件、记录由测试自己写，
/// 屏幕由测试自己画。agent 实现是真的那一份（进程里起）。
struct Stage {
    dir: PathBuf,
    session: Arc<Session>,
    talk: Arc<Talk>,
    inbox: Inbox,
    /// 假终端：写给程序的字节记在它身上
    fake: Arc<Fake>,
    time: u64,
}

impl Stage {
    fn new(name: &str) -> Stage {
        let dir = std::env::temp_dir().join(format!("kuaid-native-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let (registry, fakes) = fake_registry();
        let (term_out, mut term_inbox) = mailbox();
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/work/repo".into(),
            cols: 100,
            rows: 30,
            ..TermOpen::default()
        };
        let caller = Caller {
            conn: 1,
            request: 10,
        };
        registry
            .open(&params, Vec::new(), caller, &term_out)
            .unwrap();
        let term = term_inbox.opened().term;
        let session = registry.get(&term).unwrap();
        // 配置目录用命令行里的 `--settings` 指过去
        let settings = json!({"env": {"CLAUDE_CONFIG_DIR": dir.to_string_lossy()}}).to_string();
        let argv = vec!["claude".to_string(), "--settings".to_string(), settings];
        let plugins = Arc::new(Plugins::default());
        let talk = Talk::new(&session, Program::CLAUDE, PID, argv, 1, plugins);
        let (out, inbox) = mailbox();
        talk.watch(2, 7, &out);
        // 假终端、它的收件箱留着不放，不然会话就结束了
        let fake = fakes.lock().unwrap()[0].clone();
        std::mem::forget((registry, term_out, term_inbox, fakes));
        Stage {
            fake,
            dir,
            session,
            talk,
            inbox,
            time: 0,
        }
    }

    /// Claude Code 登记这个进程现在的会话号。
    fn register(&self, conversation: &str) {
        let text = json!({"pid": PID, "sessionId": conversation, "cwd": "/work/repo",
            "status": "idle", "version": "2.1.353"});
        let file = self.dir.join("sessions").join(format!("{PID}.json"));
        std::fs::write(file, text.to_string()).unwrap();
    }

    /// 往记录里加一行。
    fn record(&mut self, conversation: &str, mut value: serde_json::Value) {
        self.time += 1;
        value["timestamp"] = format!("2026-12-19T10:00:{:02}.000Z", self.time).into();
        let project = self.dir.join("projects").join("-work-repo");
        std::fs::create_dir_all(&project).unwrap();
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(project.join(format!("{conversation}.jsonl")))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    /// 把屏幕画成这几行。
    fn draw(&self, lines: &[&str]) {
        let text = format!("\x1b[2J\x1b[H{}", lines.join("\r\n"));
        self.session.output(text.as_bytes());
    }

    /// 走一步（不等各种间隔）。
    fn step(&self) -> State {
        self.talk.rush();
        self.talk.step(&self.session);
        self.talk.state()
    }

    fn inspect(&self) -> serde_json::Value {
        self.talk.inspect()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn kinds(state: &State) -> Vec<&'static str> {
    (state.items.iter())
        .map(|item| match &item.body {
            Body::User { .. } => "user",
            Body::Assistant { .. } => "assistant",
            Body::Command { .. } => "command",
            Body::Turn { .. } => "turn",
            _ => "other",
        })
        .collect()
}

#[test]
fn 终端里的_claude_code_看成对话_认会话_读屏_读记录_换对话() {
    let mut stage = Stage::new("talk");
    // 还没登记：认不出是哪个对话，列表里不带
    stage.draw(&["Claude Code", ""]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Starting);
    assert!(stage.talk.brief().is_none());
    assert_eq!(stage.inspect()["bound"], "pending");

    // 登记了、输入框出来了：认领，闲着
    stage.register(FIRST);
    stage.draw(&[
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Idle);
    assert_eq!(state.info.session, FIRST);
    assert_eq!(
        (state.info.mode.as_str(), state.info.version.as_str()),
        ("auto", "2.1.353")
    );
    assert!(state.items.is_empty());
    let inspect = stage.inspect();
    assert_eq!(
        (&inspect["bound"], &inspect["bind"]),
        (&json!("bound"), &json!(1))
    );
    assert_eq!(inspect["screen"]["draft"], "empty");
    assert!(stage.talk.brief().is_some());

    // 说了一句，在干活：记录里写一行出一条
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    stage.record(FIRST, json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "先跑一遍"},
            {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo test"}}]}}));
    stage.draw(&[
        "❯ 跑一下测试",
        "",
        "● 先跑一遍",
        "",
        "✻ Running… (3s · ↓ 120 tokens)",
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on · esc to interrupt",
    ]);
    let state = stage.step();
    assert_eq!(kinds(&state), ["user", "assistant", "command"]);
    assert_eq!(state.info.status, Status::Running);
    assert_eq!(state.info.model, "claude-opus-5-5");
    assert!(state.info.turn.is_some());
    assert!(state.items[2].running());
    assert_eq!(stage.inspect()["open_turn"], true);

    // 弹出确认框：等人回答，看得到在问什么
    stage.draw(&[
        "● 先跑一遍",
        "",
        RULE,
        " Bash command",
        "",
        "   cargo test",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
    ]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    assert_eq!(state.asks.len(), 1);
    let asked = stage.talk.brief().unwrap().ask.unwrap();
    assert!(matches!(
        &asked.ask.kind,
        fr_core::agent::AskKind::Approve { title, detail, choices, .. }
            if title == "Bash command" && detail == "cargo test" && choices.len() == 2
    ));

    // 批了、做完了：结果放回那一条，一轮结束
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "toolUseResult": {"stdout": "12 passed", "stderr": ""},
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "toolu_1", "content": "12 passed"}]}}),
    );
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a2", "parentUuid": "r1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "都过了"}]}}),
    );
    stage.record(
        FIRST,
        json!({"type": "system", "subtype": "turn_duration", "uuid": "d1",
        "parentUuid": "a2", "durationMs": 5000}),
    );
    stage.draw(&[
        "● 都过了",
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    let state = stage.step();
    assert_eq!(
        kinds(&state),
        ["user", "assistant", "command", "assistant", "turn"]
    );
    assert!(matches!(&state.items[2].body, Body::Command { output, .. } if output == "12 passed"));
    assert!(state.asks.is_empty());
    assert_eq!(state.info.status, Status::Idle);
    assert!(state.info.turn.is_none());
    assert_eq!(stage.inspect()["open_turn"], false);

    // 翻历史：手上有的那一段里的
    let page = stage.talk.history(3, 2).unwrap();
    assert_eq!((page.items.len(), page.first), (2, 1));
    assert_eq!(page.items[1].id, "toolu_1");

    // 用户在终端里 /clear：换了对话，原来的条目不留
    stage.register(SECOND);
    let state = stage.step();
    assert!(state.items.is_empty());
    assert_eq!(state.info.session, SECOND);
    assert_eq!(stage.inspect()["bind"], 2);

    // 这次运行结束：订阅的收到最后的状态，流结束。收到的事件照着改，和 kuaid 手上的一样
    let expected = {
        stage.talk.finish();
        stage.talk.state()
    };
    assert_eq!(expected.info.status, Status::Stopped);
    let mut client = State::default();
    loop {
        let (response, _) = stage.inbox.next();
        if !response.chunk {
            break;
        }
        let events: Vec<Event> =
            serde_json::from_value(response.result.unwrap()["events"].clone()).unwrap();
        for event in events {
            client.apply(event);
        }
    }
    assert_eq!(client, expected);
}

#[test]
fn 休眠归档的对话_一页一页往回翻_到头为零_认不得的游标报错() {
    let dir = std::env::temp_dir().join(format!("kuaid-native-page-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{FIRST}.jsonl"));
    // 五轮，每轮三条：一句话、一句回答、一轮结束
    let mut text = String::new();
    let mut parent = serde_json::Value::Null;
    for turn in 0..5 {
        let lines = [
            json!({"type": "user", "uuid": format!("u{turn}"), "parentUuid": parent,
                "message": {"role": "user", "content": format!("第 {turn} 句")}}),
            json!({"type": "assistant", "uuid": format!("a{turn}"), "parentUuid": format!("u{turn}"),
                "message": {"role": "assistant", "content": [{"type": "text", "text": "好"}]}}),
            json!({"type": "system", "subtype": "turn_duration", "uuid": format!("d{turn}"),
                "parentUuid": format!("a{turn}"), "durationMs": 1000}),
        ];
        for line in lines {
            text.push_str(&format!("{line}\n"));
        }
        parent = format!("d{turn}").into();
    }
    std::fs::write(&path, text).unwrap();
    let reference = Ref {
        program: "claude".into(),
        conversation: FIRST.into(),
        records: json!({ "path": path }),
        ..Ref::default()
    };
    let native = Native::default();
    assert!(native.reads("claude"));
    assert!(!native.reads("codex"));

    let said = |page: &History| -> Vec<String> {
        (page.items.iter())
            .filter_map(|item| match &item.body {
                Body::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let last = native.page("t1", &reference, 0, 6).unwrap();
    assert_eq!(
        (last.items.len(), said(&last)),
        (6, vec!["第 3 句".to_string(), "第 4 句".into()])
    );
    assert!(last.first > 0);
    let middle = native.page("t1", &reference, last.first, 6).unwrap();
    assert_eq!(said(&middle), vec!["第 1 句".to_string(), "第 2 句".into()]);
    assert!(middle.first > 0 && middle.first < last.first);
    let head = native.page("t1", &reference, middle.first, 6).unwrap();
    assert_eq!(
        (head.items.len(), said(&head), head.first),
        (3, vec!["第 0 句".to_string()], 0)
    );

    // 一页装得下的：到头了
    assert_eq!(native.page("t2", &reference, 0, 50).unwrap().first, 0);
    // 别的终端的游标、没翻过的终端：不认
    assert!(native.page("t2", &reference, last.first, 6).is_err());
    // 重新打开以后，原来的游标作废
    native.page("t1", &reference, 0, 50).unwrap();
    assert!(native.page("t1", &reference, middle.first, 6).is_err());
    // 记录没了
    std::fs::remove_file(&path).unwrap();
    assert!(native.page("t1", &reference, 0, 6).is_err());

    native.stop_all();
    let _ = std::fs::remove_dir_all(&dir);
}

/// 假的 Claude Code：照写进终端的字节改自己的输入框、状态，重画屏幕。
#[derive(Default)]
struct Mock {
    /// 输入框里的字（一行一项）
    draft: Vec<String>,
    busy: bool,
    asking: bool,
    /// 交上来的话、按的选项
    sent: Vec<String>,
    answered: Vec<char>,
    interrupted: u32,
    /// 每画一次变一下，装作用户的 mod 画的那一行
    ticks: u32,
    /// 吞掉回车（装作程序没收下）
    deaf: bool,
    /// 贴进来的字丢掉最后一个（装作没贴全）
    lossy: bool,
    /// 权限模式转到第几个（Shift+Tab 换下一个）
    mode: usize,
}

/// 假程序的权限模式，照 Shift+Tab 轮换的次序。
const MODES: [&str; 3] = ["auto mode on", "accept edits on", "plan mode on"];

impl Mock {
    fn typed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("\x1b[Z") {
                self.mode = (self.mode + 1) % MODES.len();
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix("\x1b[200~") {
                let (pasted, tail) = after.split_once("\x1b[201~").unwrap();
                let cut = pasted.char_indices().last().map_or(0, |(at, _)| at);
                let pasted = match self.lossy {
                    true => &pasted[..cut],
                    false => pasted,
                };
                let mut lines = pasted.split('\n').map(str::to_string);
                match self.draft.last_mut() {
                    Some(last) => last.push_str(&lines.next().unwrap()),
                    None => self.draft.push(lines.next().unwrap()),
                }
                self.draft.extend(lines);
                rest = tail;
                continue;
            }
            let key = rest.chars().next().unwrap();
            rest = &rest[key.len_utf8()..];
            match key {
                // Ctrl+U：这一行有字清这一行，没字删掉这一行
                '\x15' => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => last.clear(),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                '\r' if self.deaf => {}
                '\r' if !self.asking => {
                    let said = self.draft.join("\n");
                    if !said.is_empty() {
                        self.sent.push(said);
                        self.busy = true;
                    }
                    self.draft.clear();
                }
                '\x1b' if self.busy => {
                    self.interrupted += 1;
                    self.busy = false;
                }
                '1'..='9' if self.asking => {
                    self.answered.push(key);
                    self.asking = false;
                }
                other if !other.is_control() && !self.asking => match self.draft.last_mut() {
                    Some(last) => last.push(other),
                    None => self.draft.push(other.to_string()),
                },
                _ => {}
            }
        }
    }

    fn lines(&mut self) -> Vec<String> {
        self.ticks += 1;
        let mut lines = vec!["● 好".to_string(), String::new()];
        if self.asking {
            lines.extend(
                [
                    RULE,
                    " Bash command",
                    "",
                    "   cargo test",
                    "",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. No",
                    "",
                    " Esc to cancel · Tab to amend",
                ]
                .map(str::to_string),
            );
            return lines;
        }
        if self.busy {
            lines.push(format!("✻ Working… ({}s · ↓ 10 tokens)", self.ticks));
        }
        lines.push(format!("Model X · {} tok/s · 5h 10%", self.ticks));
        lines.push(String::new());
        lines.push(RULE.to_string());
        match self.draft.split_first() {
            None => lines.push("❯ ".to_string()),
            Some((first, more)) => {
                lines.push(format!("❯ {first}"));
                lines.extend(more.iter().map(|line| format!("  {line}")));
            }
        }
        lines.push(RULE.to_string());
        lines.push(match self.busy {
            true => format!("  ⏵⏵ {} · esc to interrupt", MODES[self.mode]),
            false => format!("  ⏵⏵ {} (shift+tab to cycle)", MODES[self.mode]),
        });
        lines
    }
}

impl Stage {
    /// 屏幕照假程序现在的样子画（开着括号粘贴）。
    fn show(&self, program: &mut Mock) {
        let text = format!("\x1b[?2004h\x1b[2J\x1b[H{}", program.lines().join("\r\n"));
        self.session.output(text.as_bytes());
    }

    /// 做一个动作；它写进终端的字节交给假程序，假程序照着重画，直到动作做完。
    fn act<T: Send + 'static>(
        &self,
        program: &mut Mock,
        action: impl FnOnce(&Talk) -> T + Send + 'static,
    ) -> T {
        let talk = self.talk.clone();
        let doing = std::thread::spawn(move || action(&talk));
        loop {
            let done = doing.is_finished();
            let bytes = std::mem::take(&mut *self.fake.written.lock().unwrap());
            if !bytes.is_empty() {
                program.typed(&bytes);
            }
            // 没人写时也重画：mod 画的那一行、转圈的计时一直在变
            self.show(program);
            if done {
                return doing.join().unwrap();
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[test]
fn 发话_打断_回答_照屏幕上的判断往终端里写() {
    let stage = Stage::new("act");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Idle);
    stage.fake.written.lock().unwrap().clear();

    // 输入框空着：贴进去、核对、回车
    stage
        .act(&mut program, |talk| talk.send("跑一下测试"))
        .unwrap();
    assert_eq!(program.sent, ["跑一下测试"]);
    assert!(program.draft.is_empty());

    // 干活时：闲着才能做的不受影响，发的话照样交给程序（它自己排着）；能打断
    assert!(program.busy);
    stage
        .act(&mut program, |talk| talk.send("第二句\n分两行"))
        .unwrap();
    assert_eq!(program.sent[1], "第二句\n分两行");
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!((program.interrupted, program.busy), (1, false));
    // 没在干活：不按
    let idle = stage.act(&mut program, |talk| talk.interrupt());
    assert!(idle.is_err());
    assert_eq!(program.interrupted, 1);

    // 终端输入框里有没发的字（三行）：清掉再发，不拼在后面
    program.draft = vec!["敲了一半".into(), "第二行".into(), "第三行".into()];
    stage.show(&mut program);
    stage
        .act(&mut program, |talk| talk.send("对话框里的这一句"))
        .unwrap();
    assert_eq!(program.sent[2], "对话框里的这一句");
    program.busy = false;

    // 程序没收下回车：字留在框里，报「未能确认已发送」，不再按
    program.deaf = true;
    let unsure = stage.act(&mut program, |talk| talk.send("没收下的"));
    assert!(unsure.is_err());
    assert_eq!(
        (program.sent.len(), program.draft.join("")),
        (3, "没收下的".into())
    );
    program.deaf = false;
    program.draft.clear();

    // 贴进去的和交的不一样：不按回车
    program.lossy = true;
    let garbled = stage.act(&mut program, |talk| talk.send("没贴全的"));
    assert!(garbled.is_err());
    assert_eq!(
        (program.sent.len(), program.draft.join("")),
        (3, "没贴全".into())
    );
    program.lossy = false;
    program.draft.clear();

    // 权限模式：按轮换的键，按到是要的那个为止；转一圈没有的不再按
    stage
        .act(&mut program, |talk| talk.set_mode("plan"))
        .unwrap();
    assert_eq!(MODES[program.mode], "plan mode on");
    assert_eq!(stage.step().info.mode, "plan");
    assert!(
        stage
            .act(&mut program, |talk| talk.set_mode("full"))
            .is_err()
    );
    assert_eq!(MODES[program.mode], "plan mode on");
    stage
        .act(&mut program, |talk| talk.set_mode("auto"))
        .unwrap();
    assert_eq!(MODES[program.mode], "auto mode on");

    // 确认框：发话、打断都不写；回答照选项的键写，过期的编号、没有的选项不写
    program.asking = true;
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    let ask = state.asks[0].id.clone();
    let before = program.sent.len();
    assert!(
        stage
            .act(&mut program, |talk| talk.send("这时发话"))
            .is_err()
    );
    assert!(stage.act(&mut program, |talk| talk.interrupt()).is_err());
    assert!(
        stage
            .act(&mut program, |talk| talk.answer("q99", "allow"))
            .is_err()
    );
    let asked = ask.clone();
    assert!(
        stage
            .act(&mut program, move |talk| talk.answer(&asked, "nope"))
            .is_err()
    );
    assert_eq!((program.sent.len(), program.asking), (before, true));
    assert!(program.answered.is_empty());
    stage
        .act(&mut program, move |talk| talk.answer(&ask, "deny"))
        .unwrap();
    assert_eq!(
        (program.answered.as_slice(), program.asking),
        (&['2'][..], false)
    );
    assert!(stage.step().asks.is_empty());
}
