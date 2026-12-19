//! 测试用的假 Claude Code（只编进调试版）：把 kuaid 拷成 `claude` 再运行 `claude fake-claude`，终端里
//! 就有一个进程名、界面、登记文件、记录都像 Claude Code 的程序，不联网、不花额度。界面测试、沙盒里
//! 上屏测试用它。
//!
//! 学的是 2.1.353 的样子：输入框上下两条线、底下一行权限模式；交一句话就干 `FAKE_CLAUDE_WORK` 毫秒
//! （默认 1500）再回一句；话里有 `ask` 的先弹确认框，有 `slow` 的干 8 秒。Ctrl+U 清一行，Esc 打断，
//! Shift+Tab 换模式，干活时交的排着。配置目录照命令行的 `--settings`、`CLAUDE_CONFIG_DIR`（都没有是
//! 主目录下的 `.claude`；测试里总要指到别处）。

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const RULE: &str =
    "────────────────────────────────────────────────────────────────────────────────";
const MODES: [(&str, &str); 4] = [
    ("⏵⏵ auto mode on (shift+tab to cycle)", "auto"),
    ("⏸ manual mode on · ? for shortcuts", "default"),
    ("⏵⏵ accept edits on (shift+tab to cycle)", "acceptEdits"),
    ("⏸ plan mode on (shift+tab to cycle)", "plan"),
];
const VERSION: &str = "2.1.353";

struct Fake {
    dir: PathBuf,
    cwd: String,
    session: String,
    /// 屏幕上的对话（一行一项）
    log: Vec<String>,
    draft: Vec<String>,
    queued: Vec<String>,
    /// 在干的那一句、什么时候做完
    working: Option<(String, Instant, Instant)>,
    /// 弹着确认框：等回答的那一句
    asking: Option<String>,
    mode: usize,
    /// 记录里上一行的编号
    last: Option<String>,
    lines: u64,
    work: Duration,
}

fn uuid(seed: u64) -> String {
    let pid = std::process::id() as u64;
    format!("fa4e0000-0000-4000-8000-{:04x}{:08x}", pid & 0xffff, seed)
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, rest) = (secs / 86400, secs % 86400);
    // 记录只要有个时间；日期照 1970 年起的天数粗算成当年的第几天不值得，写成当天的时分秒
    let _ = days;
    format!(
        "2026-01-01T{:02}:{:02}:{:02}.000Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

impl Fake {
    fn new() -> Fake {
        let home = fr_core::dir::home();
        let here = std::env::current_dir().ok();
        // 和真的一样：命令行 `--settings` 里的先于环境变量
        let args: Vec<String> = std::env::args().collect();
        let set = (fr_core::task::settings_env(&args, here.as_deref()).into_iter())
            .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
            .map(|(_, value)| value)
            .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
            .filter(|dir| !dir.is_empty());
        let dir = match set {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(home).join(".claude"),
        };
        let cwd = here
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        let work = std::env::var("FAKE_CLAUDE_WORK")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .unwrap_or(1500);
        Fake {
            dir,
            cwd,
            session: uuid(0),
            log: Vec::new(),
            draft: Vec::new(),
            queued: Vec::new(),
            working: None,
            asking: None,
            mode: 0,
            last: None,
            lines: 0,
            work: Duration::from_millis(work),
        }
    }

    /// 登记这个进程现在的会话号、在不在干活。
    fn register(&self) {
        let status = match (&self.asking, &self.working) {
            (Some(_), _) => "waiting",
            (None, Some(_)) => "busy",
            _ => "idle",
        };
        let dir = self.dir.join("sessions");
        let _ = std::fs::create_dir_all(&dir);
        let text = json!({"pid": std::process::id(), "sessionId": self.session, "cwd": self.cwd,
            "status": status, "version": VERSION});
        let _ = std::fs::write(
            dir.join(format!("{}.json", std::process::id())),
            text.to_string(),
        );
    }

    /// 往记录里加一行，接在上一行后面。
    fn record(&mut self, mut value: Value) {
        self.lines += 1;
        let id = uuid(self.lines);
        value["uuid"] = id.clone().into();
        value["parentUuid"] = self.last.clone().map_or(Value::Null, Value::from);
        value["sessionId"] = self.session.clone().into();
        value["cwd"] = self.cwd.clone().into();
        value["version"] = VERSION.into();
        value["timestamp"] = stamp().into();
        self.last = Some(id);
        let name: String = (self.cwd.chars())
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = self.dir.join("projects").join(name);
        let _ = std::fs::create_dir_all(&dir);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{}.jsonl", self.session)));
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{value}");
        }
    }

    /// 开始干一句话：话里有 `ask` 的先问。
    fn start(&mut self, text: String) {
        self.log.push(format!("❯ {}", text.replace('\n', "\n  ")));
        self.log.push(String::new());
        self.record(json!({"type": "user", "permissionMode": MODES[self.mode].1,
            "message": {"role": "user", "content": text}}));
        if text.contains("ask") {
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": "claude-fake", "content": [
                    {"type": "text", "text": "先跑一下。"},
                    {"type": "tool_use", "id": format!("toolu_{}", self.lines), "name": "Bash",
                     "input": {"command": "echo fake", "description": "Print fake"}}]}}));
            self.log.push("● 先跑一下。".into());
            self.log.push(String::new());
            self.asking = Some(text);
            return;
        }
        let long = match text.contains("slow") {
            true => Duration::from_secs(8),
            false => self.work,
        };
        self.working = Some((text, Instant::now(), Instant::now() + long));
    }

    /// 这一轮做完：回一句，写一轮结束，接着做排着的。
    fn finish(&mut self, interrupted: bool) {
        let Some((text, since, _)) = self.working.take() else {
            return;
        };
        if interrupted {
            self.record(
                json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "[Request interrupted by user]"}]}}),
            );
            self.log
                .push("∷ Interrupted · What should Claude do instead?".into());
        } else {
            let reply = format!("收到：{text}");
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": "claude-fake", "content": [{"type": "text", "text": reply}]}}));
            self.record(json!({"type": "system", "subtype": "turn_duration",
                "durationMs": since.elapsed().as_millis() as u64}));
            self.log.push(format!("● {}", reply.replace('\n', "\n  ")));
            self.log.push(String::new());
            self.log
                .push(format!("✻ Worked for {}s", since.elapsed().as_secs()));
        }
        self.log.push(String::new());
        if !self.queued.is_empty() {
            let next = self.queued.remove(0);
            self.start(next);
        }
    }

    fn typed(&mut self, bytes: &[u8]) -> bool {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("\x1b[Z") {
                self.mode = (self.mode + 1) % MODES.len();
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix("\x1b[200~") {
                let (pasted, tail) = after.split_once("\x1b[201~").unwrap_or((after, ""));
                let pasted = pasted.replace("\r\n", "\n").replace('\r', "\n");
                let mut lines = pasted.split('\n').map(str::to_string);
                if self.asking.is_none() {
                    match self.draft.last_mut() {
                        Some(last) => last.push_str(&lines.next().unwrap_or_default()),
                        None => self.draft.push(lines.next().unwrap_or_default()),
                    }
                    self.draft.extend(lines);
                }
                rest = tail;
                continue;
            }
            // 别的转义序列（方向键、焦点）：整段跳过
            if let Some(after) = rest
                .strip_prefix("\x1b[")
                .or_else(|| rest.strip_prefix("\x1bO"))
            {
                let end = after
                    .find(|c: char| c.is_ascii_alphabetic() || c == '~')
                    .map_or(after.len(), |at| at + 1);
                rest = &after[end..];
                continue;
            }
            let Some(key) = rest.chars().next() else {
                break;
            };
            rest = &rest[key.len_utf8()..];
            match (key, self.asking.is_some()) {
                // Ctrl+C、Ctrl+D：退出
                ('\x03' | '\x04', _) => return false,
                ('1' | '2', true) => {
                    let text = self.asking.take().unwrap_or_default();
                    match key {
                        '1' => {
                            self.working = Some((text, Instant::now(), Instant::now() + self.work))
                        }
                        _ => self.log.push("  ⎿  Denied".into()),
                    }
                }
                ('\x1b', true) => {
                    self.asking = None;
                    self.log.push("  ⎿  Cancelled".into());
                }
                (_, true) => {}
                ('\x15', _) => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => last.clear(),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                ('\x7f' | '\x08', _) => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => drop(last.pop()),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                ('\r', _) => {
                    let said = self.draft.join("\n");
                    self.draft.clear();
                    match (said.trim().is_empty(), self.working.is_some()) {
                        (true, _) => {}
                        (false, true) => self.queued.push(said),
                        (false, false) => self.start(said),
                    }
                }
                ('\x1b', _) if self.working.is_some() => self.finish(true),
                (other, _) if !other.is_control() => match self.draft.last_mut() {
                    Some(last) => last.push(other),
                    None => self.draft.push(other.to_string()),
                },
                _ => {}
            }
        }
        true
    }

    fn draw(&self) {
        let (cols, rows) = crate::cli::tty::size().unwrap_or((100, 30));
        let rule: String = RULE
            .chars()
            .cycle()
            .take(cols.max(20) as usize - 1)
            .collect();
        let mut lines: Vec<String> = vec![
            format!(" ▐▛███▜▌   Claude Code v{VERSION}"),
            "▝▜█████▛▘  Fake 1.0 · Test".into(),
            format!("  ▘▘ ▝▝    {}", self.cwd),
            String::new(),
        ];
        lines.extend(
            self.log
                .iter()
                .flat_map(|line| line.split('\n').map(str::to_string)),
        );
        if self.asking.is_some() {
            lines.extend(
                [
                    rule.as_str(),
                    " Bash command",
                    "",
                    "   echo fake",
                    "   Print fake",
                    "",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. No",
                    "",
                    " Esc to cancel · Tab to amend",
                ]
                .map(str::to_string),
            );
        } else {
            if let Some((_, since, _)) = &self.working {
                let secs = since.elapsed().as_secs();
                lines.push(format!("✻ Working… ({secs}s · ↓ 10 tokens)"));
                lines.push(String::new());
            }
            lines.push(rule.clone());
            match self.draft.split_first() {
                None if !self.queued.is_empty() => lines.push("❯ ".into()),
                None => lines.push("❯ ".into()),
                Some((first, more)) => {
                    lines.push(format!("❯ {first}"));
                    lines.extend(more.iter().map(|line| format!("  {line}")));
                }
            }
            lines.push(rule);
            let tail = match self.working.is_some() {
                true => " · esc to interrupt",
                false => "",
            };
            lines.push(format!("  {}{tail}", MODES[self.mode].0));
        }
        // 只画得下的最后几行
        let keep = lines.len().saturating_sub(rows.max(4) as usize - 1);
        let mut out = String::from("\x1b[?25l\x1b[H\x1b[2J");
        out.push_str(&lines[keep..].join("\r\n"));
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
    }
}

/// `claude fake-claude`：在这个终端里装成 Claude Code，到输入关了、按 Ctrl+C 为止。
pub fn run() {
    let Ok(_raw) = crate::cli::tty::raw() else {
        eprintln!("fake-claude 要在终端里运行");
        std::process::exit(2);
    };
    let (keys, typed) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match crate::cli::tty::read_keys(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if keys.send(buf[..read].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut fake = Fake::new();
    print!("\x1b[?2004h");
    fake.register();
    fake.draw();
    loop {
        match typed.recv_timeout(Duration::from_millis(200)) {
            Ok(bytes) => {
                if !fake.typed(&bytes) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if (fake.working.as_ref()).is_some_and(|(_, _, until)| Instant::now() >= *until) {
            fake.finish(false);
        }
        fake.register();
        fake.draw();
    }
    let _ = std::fs::remove_file(
        (fake.dir.join("sessions")).join(format!("{}.json", std::process::id())),
    );
    print!("\x1b[?2004l\x1b[?25h\r\n");
}
