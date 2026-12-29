//! `codex fake-threads`：照 Codex 0.179 那样开、换对话的替身，只在调试版里。开着的对话各占一把写锁（另有一把没有
//! 记录的），说了第一句话才建记录。命令行里可以写 `resume <会话号>`；有 `old` 的不占锁，像早先的版本。
//!
//! 在它里面：`/new` 换成新开的，`/resume <会话号>` 换成以前的，`/more` 另开一个、原来的还开着（在「命令中心」里
//! 新建的那样），`/show <会话号>` 换到开着的另一个，`/quit` 退出；别的都是一句话，回答 `收到：<话>`。
//! `/ask` 问三题、不等回答，这一轮一直开着（见 [`Later`]），`/over` 做完这一轮，`/again` 做完马上又问；这中间说的话加进这一轮。
//! `/think` 想几下（只有小标题）、跑一条命令：一轮正开着时接着开着，不然答一句就做完。
//! `/fast` 开关快速，状态行上模型后面多一个 `fast`。
//! 配置目录的 `breaks` 里写着几，接下来就有几个回车被当成内容里的换行：Windows 上的真的在电脑忙时会这样。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::fake::stamp;

struct Thread {
    id: String,
    /// 占着的锁。退出、换掉时放开，删掉文件
    lock: Option<File>,
}

/// 问了接着干活的一题（`request_user_input_async`）。按 `shift+←` 打开、看下一题，`shift+→` 退回去，`ctrl+]` 跳过，
/// 回车交；没有选项的、指着 `Other` 的能打字。
struct Later {
    /// `call_1`，和它里面第几题
    call: String,
    at: usize,
    title: &'static str,
    options: &'static [&'static str],
    pointed: usize,
    typed: String,
}

/// `/ask` 问的
const ASKED: [(&str, &[&str]); 3] = [
    (
        "备份存到哪里？现在的磁盘快满了。",
        &["另一块磁盘", "网络硬盘"],
    ),
    ("每天几点备份？", &["凌晨 3 点", "中午"]),
    ("保留几天？", &[]),
];

struct Fake {
    home: PathBuf,
    cwd: String,
    /// 早先的版本：不占锁
    old: bool,
    open: Vec<Thread>,
    /// 屏幕上是第几个
    shown: usize,
    /// 说过的话
    said: BTreeMap<String, Vec<String>>,
    draft: String,
    fast: bool,
    /// 开着的一轮（`/ask`）
    turn: Option<String>,
    asks: Vec<Later>,
    /// 正开着第几题
    page: Option<usize>,
}

/// 开一个对话给的会话号：UUID 第 7 版，开头是时刻。
fn fresh_id() -> String {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let (ms, n) = (
        fr_core::store::now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    );
    let pid = std::process::id();
    format!(
        "{:08x}-{:04x}-7{n:03x}-8000-{pid:012x}",
        ms >> 16,
        ms & 0xffff
    )
}

impl Fake {
    fn new(args: &[&str]) -> Fake {
        let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
        let home = home.unwrap_or_else(|| PathBuf::from(fr_core::dir::home()).join(".codex"));
        let mut fake = Fake {
            home,
            cwd: (std::env::current_dir()).map_or(String::new(), |dir| dir.display().to_string()),
            old: args.contains(&"old"),
            open: Vec::new(),
            shown: 0,
            said: BTreeMap::new(),
            draft: String::new(),
            turn: None,
            fast: false,
            asks: Vec::new(),
            page: None,
        };
        let resumed = args.iter().skip_while(|arg| **arg != "resume").nth(1);
        fake.take(resumed.map_or_else(fresh_id, |id| id.to_string()));
        fake
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.home
            .join("thread-writer-locks")
            .join(format!("{id}.lock"))
    }

    fn take(&mut self, id: String) {
        let lock = (!self.old).then(|| {
            let path = self.lock_path(&id);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let file = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path);
            let file = file.unwrap();
            file.try_lock().unwrap();
            file
        });
        self.open.push(Thread { id, lock });
        self.shown = self.open.len() - 1;
    }

    fn release(&mut self, at: usize) {
        let thread = self.open.remove(at);
        if thread.lock.is_some() {
            drop(thread.lock);
            let _ = std::fs::remove_file(self.lock_path(&thread.id));
        }
    }

    fn id(&self) -> String {
        self.open[self.shown].id.clone()
    }

    /// 屏幕上那个对话的记录；没说过话的建一份。
    fn record(&self) -> PathBuf {
        let id = self.id();
        let now = stamp();
        let day =
            (now[..10].split('-')).fold(self.home.join("sessions"), |dir, part| dir.join(part));
        let suffix = format!("-{id}.jsonl");
        let found = (std::fs::read_dir(&day).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().ends_with(&suffix));
        found.unwrap_or_else(|| {
            std::fs::create_dir_all(&day).unwrap();
            let path = day.join(format!("rollout-{}{suffix}", now[..19].replace(':', "-")));
            let meta = json!({ "timestamp": now, "type": "session_meta", "payload": {
                "id": id, "timestamp": now, "cwd": self.cwd, "source": "cli", "cli_version": "0.179.0",
            }});
            std::fs::write(&path, format!("{meta}\n")).unwrap();
            path
        })
    }

    /// 往记录里写一行。
    fn write(&self, payload: Value) {
        let mut record = File::options().append(true).open(self.record()).unwrap();
        let line = json!({ "timestamp": stamp(), "type": "event_msg", "payload": payload });
        writeln!(record, "{line}").unwrap();
    }

    /// 问三题，不等回答。
    fn ask(&mut self) {
        let (call, turn) = (format!("call_{}", fresh_id()), fresh_id());
        self.write(json!({ "type": "task_started", "turn_id": turn }));
        let asked: Vec<Value> = (ASKED.iter())
            .map(|(title, options)| {
                let options = (!options.is_empty()).then_some(options);
                json!({ "title": title, "options": options })
            })
            .collect();
        let titles = ASKED.map(|(title, _)| title).join("\n\n");
        let item = |body: Value| json!({ "type": "item_completed", "turn_id": turn, "item": body });
        self.write(item(json!({ "type": "UserMessage", "id": fresh_id(),
            "content": [{ "type": "text", "text": "/ask" }] })));
        self.write(item(
            json!({ "type": "AgentMessage", "id": call, "delivery": "async",
            "content": [{ "type": "Text", "text": titles }], "questions": asked }),
        ));
        self.turn = Some(turn);
        let all = ASKED.iter().enumerate();
        self.asks = all
            .map(|(at, (title, options))| Later {
                call: call.clone(),
                at,
                title,
                options,
                pointed: 0,
                typed: String::new(),
            })
            .collect();
    }

    /// 思考只给小标题，中间夹着命令。
    fn think(&self) {
        let turn = self.turn.clone().unwrap_or_else(fresh_id);
        let item = |mut body: Value| {
            body["id"] = fresh_id().into();
            self.write(json!({ "type": "item_completed", "turn_id": turn, "item": body }));
        };
        let think = |title: &str| {
            item(json!({ "type": "Reasoning", "summary_text": [format!("**{title}**")] }));
        };
        if self.turn.is_none() {
            self.write(json!({ "type": "task_started", "turn_id": turn }));
        }
        let said = json!([{ "type": "text", "text": "/think" }]);
        item(json!({ "type": "UserMessage", "content": said }));
        for title in ["Checking the disk", "Refining the numbers"] {
            think(title);
        }
        item(
            json!({ "type": "CommandExecution", "command": ["bash", "-lc", "df -h"],
            "status": "completed", "exit_code": 0, "aggregated_output": "/ 120G 98G 22G" }),
        );
        for title in ["Comparing the options", "Planning the summary"] {
            think(title);
        }
        if self.turn.is_some() {
            return;
        }
        let said = json!([{ "type": "Text", "text": "想好了" }]);
        item(json!({ "type": "AgentMessage", "content": said }));
        self.write(json!({ "type": "task_complete", "turn_id": turn, "duration_ms": 50 }));
    }

    /// 这一轮做完：没答的几题不再问。
    fn over(&mut self) {
        if let Some(turn) = self.turn.take() {
            let done = json!({ "type": "task_complete", "turn_id": turn, "duration_ms": 50 });
            self.write(done);
        }
        self.asks.clear();
        self.page = None;
    }

    /// 开着的那一题按了 `key`。
    fn press(&mut self, key: &str) {
        let count = self.asks.len();
        let Some(at) = self.page else {
            if key == "\x1b[1;2D" && count > 0 {
                self.page = Some(0);
            }
            return;
        };
        let one = &mut self.asks[at];
        let own = one.pointed == one.options.len();
        match key {
            "\x1b[1;2D" => self.page = Some((at + 1).min(count - 1)),
            "\x1b[1;2C" => self.page = at.checked_sub(1),
            "\x1b[A" => one.pointed = one.pointed.saturating_sub(1),
            "\x1b[B" => one.pointed = (one.pointed + 1).min(one.options.len()),
            "\x15" if own => one.typed.clear(),
            "\r" | "\x1d" => {
                let answer = match own {
                    true => one.typed.clone(),
                    false => one.options[one.pointed].to_string(),
                };
                if key == "\r" && answer.is_empty() {
                    return;
                }
                let one = self.asks.remove(at);
                self.page = (!self.asks.is_empty()).then_some(if at < count - 1 { at } else { 0 });
                if key == "\r" {
                    let id = json!(["request_user_input_async", one.call, one.at]).to_string();
                    let reply =
                        json!([{ "answer": answer, "question": one.title, "questionItemId": id }]);
                    let tag = "send_user_message_question_reply";
                    let text = format!("<{tag}>\n{reply}\n</{tag}>");
                    self.write(
                        json!({ "type": "item_completed", "turn_id": self.turn, "item": {
                            "type": "UserMessage", "id": fresh_id(),
                            "content": [{ "type": "text", "text": text }],
                        }}),
                    );
                }
            }
            key if own && !key.starts_with('\x1b') => one.typed.push_str(key),
            _ => {}
        }
    }

    fn say(&mut self, text: &str) {
        let (id, open) = (self.id(), self.turn.clone());
        let turn = open.clone().unwrap_or_else(fresh_id);
        let mut record = File::options().append(true).open(self.record()).unwrap();
        let mut write = |payload: Value| {
            let line = json!({ "timestamp": stamp(), "type": "event_msg", "payload": payload });
            writeln!(record, "{line}").unwrap();
        };
        let item = |kind: &str, text: &str| {
            let word = if kind == "UserMessage" {
                "text"
            } else {
                "Text"
            };
            json!({ "type": "item_completed", "thread_id": id, "turn_id": turn, "item": {
                "type": kind, "id": fresh_id(), "content": [{ "type": word, "text": text }],
            }})
        };
        if open.is_none() {
            write(json!({ "type": "task_started", "turn_id": turn }));
        }
        write(item("UserMessage", text));
        write(item("AgentMessage", &format!("收到：{text}")));
        if open.is_none() {
            write(json!({ "type": "task_complete", "turn_id": turn, "duration_ms": 50 }));
        }
        let said = self.said.entry(id.clone()).or_default();
        said.push(text.to_string());
        // 名字是头一句话
        if self.name(&id).is_none() {
            let index = File::options().append(true).create(true).open(self.index());
            let line = json!({ "id": id, "thread_name": text, "updated_at": stamp() });
            writeln!(index.unwrap(), "{line}").unwrap();
        }
    }

    fn index(&self) -> PathBuf {
        self.home.join("session_index.jsonl")
    }

    fn name(&self, id: &str) -> Option<String> {
        let index = std::fs::read_to_string(self.index()).ok()?;
        let line = index
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let named = line.into_iter().find(|line| line["id"] == id)?;
        named["thread_name"].as_str().map(str::to_string)
    }

    /// 这个回车当成换行。
    fn breaks(&self) -> bool {
        let file = self.home.join("breaks");
        let left = std::fs::read_to_string(&file).ok();
        let left = left.and_then(|left| left.trim().parse::<u32>().ok());
        let Some(rest) = left.and_then(|left| left.checked_sub(1)) else {
            return false;
        };
        !self.draft.is_empty() && std::fs::write(file, rest.to_string()).is_ok()
    }

    /// 发出去一句。要退出是 false。
    fn enter(&mut self) -> bool {
        let text = std::mem::take(&mut self.draft).trim().to_string();
        let (command, rest) = text.split_once(' ').unwrap_or((&text, ""));
        let now = self.shown;
        match command {
            "" => {}
            "/quit" => return false,
            "/new" | "/resume" => {
                self.take(if rest.is_empty() {
                    fresh_id()
                } else {
                    rest.to_string()
                });
                self.release(now);
                self.shown = self.open.len() - 1;
            }
            "/more" => self.take(fresh_id()),
            "/ask" => self.ask(),
            "/over" => self.over(),
            "/again" => {
                self.over();
                self.ask();
            }
            "/think" => self.think(),
            "/fast" => self.fast = !self.fast,
            "/show" => {
                let at = self.open.iter().position(|thread| thread.id == rest);
                self.shown = at.unwrap_or(now);
            }
            _ => self.say(&text),
        }
        true
    }

    fn draw(&self) {
        let (cols, _) = crate::cli::tty::size().unwrap_or((80, 24));
        let rule = "─".repeat(cols.into());
        let id = self.id();
        let said = self.said.get(&id).map_or(&[][..], Vec::as_slice);
        let name = self
            .name(&id)
            .map_or(String::new(), |name| format!(" · {name}"));
        let mut screen = String::from("\x1b[2J\x1b[H");
        for text in said.iter().rev().take(4).rev() {
            screen += &format!("› {text}\r\n\r\n• 收到：{text}\r\n\r\n");
        }
        if !self.asks.is_empty() {
            screen += "• Queued follow-up inputs\r\n";
        }
        if let Some(at) = self.page {
            let (one, count) = (&self.asks[at], self.asks.len());
            screen += "\r\n";
            if count > 1 {
                screen += &format!("  {} of {count}\r\n", at + 1);
            }
            screen += &format!("  {}\r\n\r\n", one.title);
            for (at, name) in one.options.iter().chain(&["Other"]).enumerate() {
                let mark = if at == one.pointed { "›" } else { " " };
                let own = at == one.options.len();
                let name = if own && !one.typed.is_empty() {
                    &one.typed
                } else {
                    *name
                };
                screen += &match one.options.is_empty() {
                    true if one.typed.is_empty() => "  Type your answer\r\n".to_string(),
                    true => format!("  {}\r\n", one.typed),
                    false => format!("  {mark} {}. {name}\r\n", at + 1),
                };
            }
            let back = if at == 0 {
                "main prompt"
            } else {
                "prev question"
            };
            screen += &format!("\r\n  enter submit   ctrl+] skip   shift+→ {back}");
            if at + 1 < count {
                screen += "   shift+← next question";
            }
            // 光标停在末尾那一项上
            print!("{screen}\x1b[2A\r");
            let _ = std::io::stdout().flush();
            return;
        }
        match self.asks.len() {
            0 => {}
            1 => screen += "  ? 1 question · 15s\r\n    shift+← to answer\r\n\r\n",
            n => screen += &format!("  ? {n} questions\r\n    shift+← to answer\r\n\r\n"),
        }
        let hint = "\x1b[2mAsk Codex to do anything\x1b[0m";
        let draft = match self.draft.is_empty() {
            true => hint.to_string(),
            false => self.draft.replace('\n', "\r\n  "),
        };
        screen += &format!("{rule}\r\n\x1b7› {draft}\r\n{rule}\r\n");
        let foot = match self.turn {
            Some(_) => "← for agents · esc to interrupt",
            None => "? for shortcuts",
        };
        let fast = if self.fast { " fast" } else { "" };
        screen += &format!(
            "  GPT-6.2-Sol medium{fast} · {}{name}\r\n  {foot}",
            self.cwd
        );
        let last = self.draft.rsplit('\n').next().unwrap_or_default();
        let typed = 2 + unicode_width::UnicodeWidthStr::width(last);
        let down = "\x1b[B".repeat(self.draft.matches('\n').count());
        print!("{screen}\x1b8{down}\x1b[{typed}C");
        let _ = std::io::stdout().flush();
    }
}

pub fn run(args: &[&str]) {
    let Ok(_raw) = crate::cli::tty::raw() else {
        eprintln!("fake-threads 要在终端里运行");
        std::process::exit(2);
    };
    let mut fake = Fake::new(args);
    // 没有记录、也没人看得到的一个，真的也占着一把
    let extra = fresh_id();
    if !fake.old {
        fake.take(extra);
        fake.shown = 0;
    }
    let mut left: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    'all: loop {
        fake.draw();
        let read = match crate::cli::tty::read_keys(&mut buf) {
            Ok(read) if read > 0 => read,
            _ => break,
        };
        left.extend(&buf[..read]);
        let Ok(text) = String::from_utf8(left.clone()) else {
            continue;
        };
        left.clear();
        // 粘贴的标记、换行的按键去掉；别的控制键不认
        let text = text
            .replace("\x1b[200~", "")
            .replace("\x1b[201~", "")
            .replace("\x1b\r", " ");
        let mut rest = text.as_str();
        while let Some(c) = rest.chars().next() {
            let long = ["\x1b[1;2D", "\x1b[1;2C", "\x1b[A", "\x1b[B"];
            let key = long.into_iter().find(|key| rest.starts_with(key));
            let mut key = key.unwrap_or(&rest[..c.len_utf8()]);
            rest = &rest[key.len()..];
            // 后面紧跟着字的回车是贴进来的换行：真的也靠字来得快认
            let c = match c == '\r' && !rest.is_empty() && !rest.starts_with(['\x1b', '\r']) {
                true => {
                    key = "\n";
                    '\n'
                }
                false => c,
            };
            if fake.page.is_some() || key.len() > 4 {
                fake.press(key);
                continue;
            }
            match c {
                '\r' if fake.breaks() => fake.draft.push('\n'),
                '\r' if !fake.enter() => break 'all,
                '\r' => {}
                '\x15' => fake.draft.clear(),
                '\x7f' | '\x08' => drop(fake.draft.pop()),
                c if c.is_control() && c != '\n' => {}
                c => fake.draft.push(c),
            }
        }
    }
    while !fake.open.is_empty() {
        fake.release(0);
    }
    print!("\x1b[2J\x1b[H");
}
