//! 编进 kuaid 的 Antigravity 对话：从开对话到读记录、批准、打断、换选项、恢复，走一遍。程序是替身。

use super::*;

const CONVERSATION: &str = "0f52a339-3cb6-42ce-a2ba-2dff222bdbf8";

/// 替身的 agy 1.6.4：照它的样子画屏、写记录和启动日志（会话号从那里认）。画在主屏上，放不下的只画最下面一屏，改了大小连
/// 往回翻的记录一起重画（那时的行数记进 `rows.log`）。说一句答一句；「跑一下」「跑一长串」要人批准一条命令，「慢慢来」
/// 一直干活、按 Esc 停下，「坏了」画上出错的原话，「问配料」问一题多选（1.6.7 的样子），「后台跑」起一条后台命令：
/// 按 Ctrl+K 停掉，和人在 `/tasks` 里停一样不写进记录。「派一个」派一个子代理，往终端报着在干活；按 Ctrl+L 停掉，只报做完了。
const AGY: &str = r#"
const fs = require("node:fs"), path = require("node:path");
const home = path.join(__dirname, "..", "..", "..");
const args = process.argv.slice(2);
const value = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : "");
if (args.includes("--version")) return console.log("1.6.4");
if (args.includes("models")) return console.log("gemini-4-neon-low\tGemini Neon (Low)\ngemini-4-neon-high\tGemini Neon (High)\ngemini-helium-low\tGemini Helium (Low)");
fs.appendFileSync(path.join(home, "agy.log"), JSON.stringify(args) + "\n");
const id = value("--conversation") || "CONVERSATION";
const data = path.join(home, ".gemini", "antigravity-cli");
fs.mkdirSync(path.join(data, "log"), { recursive: true });
fs.writeFileSync(
  path.join(data, "log", `cli-${Date.now()}.log`),
  `I1 a.go:1] Starting language server process with pid ${process.pid}\nI1 a.go:2] Created conversation ${id}\n`,
);

const logs = path.join(data, "brain", id, ".system_generated", "logs");
const file = path.join(logs, "transcript_full.jsonl");
let step = fs.existsSync(file) ? fs.readFileSync(file, "utf8").trim().split("\n").length : 0;
const put = (entry) => {
  fs.mkdirSync(logs, { recursive: true });
  fs.appendFileSync(file, JSON.stringify({ step_index: step++, status: "DONE", created_at: new Date().toISOString(), ...entry }) + "\n");
};
const model = () => `gemini-4-neon-${effort}`;
const say = (more) => put({ type: "PLANNER_RESPONSE", response_id: "r", model: model(), input_tokens: 1000, ...more });
const result = (text) => put({ type: "GENERIC", content: `Created At: ${new Date().toISOString()}\nCompleted At: ${new Date().toISOString()}\n${text}` });

let effort = value("--effort") || "low", mode = args.includes("--dangerously-skip-permissions") ? "auto" : value("--mode");
// 和真的一样：没另给设置的默认是「自动」。它要起来一阵才能用，这以前写着每次询问，没人按过轮换的键就自己变过去
let ready = false, waits = mode === "auto" || (!mode && !args.includes("--settings"));
if (waits) mode = "";
setTimeout(() => {
  ready = true;
  if (waits) mode = "auto";
  draw();
}, LATE);
const modes = () => ["plan", "", "accept-edits", ...(ready ? ["auto"] : [])];
let draft = "", pasting = false, state = "idle", shown = [], command = "", jobs = [];
const TOPPINGS = ["奶酪", "火腿"];
let quiz = { at: 0, on: [], own: null };
const submit = (text) => {
  draft = "";
  shown.push(`> ${text}`, "");
  put({ type: "USER_INPUT", content: `<USER_REQUEST>\n${text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\n</ADDITIONAL_METADATA>` });
  fs.appendFileSync(path.join(data, "history.jsonl"), JSON.stringify({ display: text, workspace: process.cwd(), conversationId: id }) + "\n");
  if (text === "慢慢来") state = "busy";
  else if (text === "跑一下" || text === "跑一长串") {
    command = text === "跑一下" ? "echo built" : Array.from({ length: 12 }, (_, at) => `echo row${at + 1}`).join("\n");
    say({ tool_calls: [{ name: "run_command", args: { CommandLine: command, Cwd: process.cwd(), toolSummary: "Build" } }] });
    state = "ask";
  } else if (text === "问配料") {
    say({ tool_calls: [{ name: "ask_question", args: { questions: [{ question: "加哪些配料？" }] } }] });
    quiz = { at: 0, on: [], own: null };
    state = "pick";
  } else if (text === "后台跑") {
    say({ tool_calls: [{ name: "run_command", args: { CommandLine: "npm run build", Cwd: process.cwd() } }] });
    result(`Tool is running as a background task with task id: ${id}/task-${step}\n`);
    jobs.push("npm run build");
    answer("在后台了");
  } else if (text === "派一个") {
    say({ tool_calls: [{ name: "invoke_subagent", args: { Role: "Runner", Prompt: "跑" } }] });
    result(`Created the following subagent:\n${JSON.stringify({ conversationId: "sub-1", logAbsoluteUri: "" }, null, 2)}\n`);
    tell("working");
    answer("派了");
  } else if (text === "坏了") {
    step++;
    shown.push("⚠ agent executor error: request failed: Bad Gateway", "Error ID: 0-1", "");
  } else answer(`收到：${text}`);
};
const tell = (state) => process.stdout.write(`\x1b]7501;state=${state}\x07`);
const answer = (text) => {
  say({ content: text });
  shown.push(`  ${text}`, "");
};
const pick = (key) => {
  const own = quiz.at === TOPPINGS.length;
  const done = () => {
    const picked = [...TOPPINGS.filter((_, nth) => quiz.on.includes(nth)), quiz.own].filter(Boolean).join(", ");
    state = "idle";
    result(`A1: ${picked}`);
    answer(`选了 ${picked}`);
  };
  if (quiz.own !== null) {
    if (key === "\x1b") quiz.own = null;
    else if (key === "\r") quiz.own && done();
    else if (key >= " ") quiz.own += key;
  } else if (key === "\x1b[A") quiz.at = Math.max(quiz.at - 1, 0);
  else if (key === "\x1b[B") quiz.at = Math.min(quiz.at + 1, TOPPINGS.length);
  else if (key === " " && !own) quiz.on = quiz.on.includes(quiz.at) ? quiz.on.filter((nth) => nth !== quiz.at) : [...quiz.on, quiz.at];
  else if (key === "\r") own ? (quiz.own = "") : done();
};
const press = (key) => {
  if (key === "\x03") process.exit(0);
  if (key === "\x1b[Z") {
    waits = false;
    return void (mode = modes()[(modes().indexOf(mode) + 1) % modes().length]);
  }
  if (/^\x1b\[20[01]~$/.test(key)) return void (pasting = key === "\x1b[200~");
  if (pasting) return void (draft += key.replace("\r", "\n"));
  if (state === "pick") return pick(key);
  if (key === "\x0b") return void (jobs = []);
  if (key === "\x0c") return void tell("done");
  if (state === "ask") {
    if (key !== "1" && key !== "4") return;
    state = "idle";
    if (key === "4") return void put({ type: "GENERIC", status: "ERROR", error: "user denied permission", content: "user denied permission" });
    result("Command exited with code 0.\n\nCommand output:\nbuilt\n");
    answer("跑完了");
  } else if (state === "busy") {
    if (key !== "\x1b") return;
    state = "idle";
    shown.push("  ⎿  Interrupted · What should Antigravity CLI do instead?");
  } else if (key === "\x15") draft = "";
  else if (key === "\r") draft && submit(draft);
  else if (key >= " " && !key.startsWith("\x1b")) draft += key;
};

const cols = () => process.stdout.columns;
const rule = () => "─".repeat(cols());
const foot = (left) => {
  let right = `${mode ? `${mode} · ` : ""}Gemini Neon · ${effort}`;
  // 放不下的整段不写
  if (left.length + right.length + 3 > cols()) right = "";
  return `\x1b[2m${left.padEnd(cols() - right.length - 1)}${right}\x1b[0m`;
};
const body = () => {
  if (state === "ask") {
    const lines = command.split("\n").map((line) => `   ${line}`);
    if (lines.length > 4) lines.splice(4, lines.length, `   ⋯ (${lines.length - 4} lines hidden)`);
    const start = `for commands that start with '${command.length > 80 ? `${command.slice(0, 80)}\n...` : command}'`;
    const options = ["> 1. Yes, run command", `  2. Yes, and always allow in this conversation ${start}`, `  3. Yes, and always allow ${start} (Persist to settings.json)`, "  4. No, cancel"];
    return ["Command", rule(), "", "Requesting permission for:", ...lines, "", "Run this command?", ...options.join("\n").split("\n"), "", "  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command · ctrl+r Review", foot("esc to cancel")];
  }
  if (state === "pick") {
    const point = (nth) => (nth === quiz.at ? ">" : " ");
    const options = [...TOPPINGS.map((name, nth) => `${point(nth)} ${nth + 1}. [${quiz.on.includes(nth) ? "x" : " "}] ${name}`), `${point(TOPPINGS.length)} ${TOPPINGS.length + 1}. Write-in...`];
    const keys = quiz.own === null ? ["  ↑/↓ navigate · space toggle · enter submit · esc skip"] : ["  Your answer:", `  ${quiz.own}`, "", "  enter submit · esc back"];
    return ["Question", rule(), "", "Question 1/1: 加哪些配料？", "", ...options, "", ...keys, foot("esc to cancel")];
  }
  const busy = state === "busy";
  const below = jobs.length > 0 ? [...jobs.map((line) => `  ● [12:00:00] ${line} running`), rule()] : [];
  return [...(busy ? ["⣯ Generating... 4s"] : []), rule(), ...draft.split("\n").map((line, at) => `${at ? " " : ">"} ${line}`), rule(), ...below, foot(busy ? "esc to cancel" : draft ? "" : "? for shortcuts")];
};
const draw = () => {
  const [seen, rows] = [shown.slice(-8), body()];
  const at = seen.length + (state === "busy" ? 3 : 2) + draft.split("\n").length - 1;
  const lines = [...seen, ...rows].slice(-process.stdout.rows).map((line) => `${line}\x1b[K`).join("\r\n");
  process.stdout.write(`\x1b[H${lines}\x1b[J${state === "ask" || state === "pick" ? "\x1b[?25l" : `\x1b[?25h\x1b[${at};3H`}`);
};
process.stdout.write("\x1b[?2004h");
const first = value("-i");
if (first) submit(first);
draw();
let redraw;
process.stdout.on("resize", () => {
  fs.appendFileSync(path.join(home, "rows.log"), `${process.stdout.rows}\n`);
  // 和真的一样：清了屏，过一下才从头画
  process.stdout.write("\x1b[2J\x1b[3J\x1b[H");
  clearTimeout(redraw);
  redraw = setTimeout(draw, 200);
});
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (data) => {
  for (const key of data.match(/\x1b\[\d*[~A-Z]|[^]/g)) press(key);
  draw();
});
"#;

/// 替身的「自动」起来这么久才能用。
const LATE: Duration = Duration::from_millis(2500);

struct Desk {
    home: Home,
    command: String,
    code: String,
}

impl Desk {
    fn new() -> Option<Desk> {
        let mut home = Home::shipped()?;
        let script = AGY.replace("CONVERSATION", CONVERSATION);
        let script = script.replace("LATE", &LATE.as_millis().to_string());
        let command = fake_program(&mut home, "agy", &script);
        let code = home.dir.join("code");
        std::fs::create_dir_all(&code).unwrap();
        Some(Desk {
            home,
            command,
            code: code.to_string_lossy().into_owned(),
        })
    }

    fn open(&self, key: &str, more: Value) -> String {
        let mut ask =
            json!({ "agent": "agy", "command": self.command, "cwd": self.code, "key": key });
        for (name, value) in more.as_object().unwrap() {
            ask[name] = value.clone();
        }
        let opened = self.home.api("chat.open", ask);
        let term = opened["id"].as_str().unwrap().to_string();
        self.home.talking(&term, "idle");
        term
    }

    fn send(&self, term: &str, text: &str) {
        (self.home).api("chat.send", json!({ "id": term, "text": text }));
    }

    fn items(&self, term: &str) -> Vec<Value> {
        let ask = json!({ "id": term, "before": 1000, "limit": 1000 });
        let found = self.home.api("chat.history", ask);
        found["items"].as_array().unwrap().clone()
    }

    /// 等到最后一条是 `kind`、`check` 认的，回它。
    fn last(&self, term: &str, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        self.home.wait_or(
            what,
            || self.items(term).pop().filter(|item| check(item)),
            || json!(self.items(term)).to_string(),
        )
    }

    fn said(&self, term: &str, text: &str) {
        self.home.wait_or(
            text,
            || {
                let items = self.items(term);
                let said = |item: &Value| item["kind"] == "assistant" && item["text"] == text;
                items.iter().any(said).then_some(())
            },
            || json!(self.items(term)).to_string(),
        );
    }
}

#[test]
fn 随_kuai_提供的_agy_说话_批准_打断_出错() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "auto", "effort": "high" }));
    let args = std::fs::read_to_string(home.dir.join("agy.log")).unwrap();
    assert!(
        args.contains(r#"["--effort","high","--mode","auto"]"#),
        "{args}"
    );
    // 它起来一阵以后自己重画一次：正好这时发话会叫人重试
    std::thread::sleep(LATE);
    desk.send(&term, "你好");
    desk.said(&term, "收到：你好");
    let shown = home.talking(&term, "idle");
    assert_eq!(shown["talk"]["session"], CONVERSATION, "{shown}");
    assert_eq!(shown["talk"]["model"], "gemini-4-neon", "{shown}");

    // 要批准的命令：画面上问，记录里等着，答了接着跑
    let events = Events::new(home, &term);
    desk.send(&term, "跑一下");
    let ask = events.asked();
    // 记录里已经有这次调用的只写是哪一条，还没有的照屏幕写一份
    let about = match ask["item"].as_str() {
        Some(id) => (desk.items(&term).into_iter())
            .find(|item| item["id"] == id)
            .unwrap(),
        None => ask["what"].clone(),
    };
    assert_eq!(about["command"], "echo built", "{ask}");
    let choice = &ask["choices"][0];
    assert_eq!(choice["kind"], "allow", "{ask}");
    let answer = json!({ "id": term, "ask": ask["id"], "choice": choice["id"] });
    home.api("chat.answer", answer);
    desk.said(&term, "跑完了");
    let items = desk.items(&term);
    let ran = items.iter().find(|item| item["kind"] == "command").unwrap();
    assert_eq!(
        json!([ran["command"], ran["output"], ran["exit"], ran["status"]]),
        json!(["echo built", "built", 0, "done"])
    );

    // 打断的、出错的记录里都不写，照画面记
    home.talking(&term, "idle");
    desk.send(&term, "慢慢来");
    home.talking(&term, "running");
    home.kuai(&["session", "cancel", &term]);
    home.talking(&term, "idle");
    desk.last(&term, "停下的一轮", |item| {
        item["outcome"] == "stopped"
    });
    desk.send(&term, "坏了");
    desk.last(&term, "出错的一轮", |item| item["outcome"] == "failed");
    let items = desk.items(&term);
    let error = items.iter().find(|item| item["kind"] == "error").unwrap();
    let text = error["text"].as_str().unwrap();
    assert!(text.ends_with("Bad Gateway"), "{error}");

    // 能选的模型：从插件进程里请常驻进程去问的
    let models = home.kuai(&["models", "agy", "-q"]);
    assert!(models.contains("gemini-helium"), "{models}");
}

/// 勾了一项又自己写：「自己写」不当选项列，直接写在题下；写的连同勾上的一起交。
#[test]
fn 随_kuai_提供的_agy_多选的提问_勾了一项再自己写() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "edits" }));
    let events = Events::new(home, &term);
    desk.send(&term, "问配料");
    let ask = events.asked();
    let question = &ask["questions"][0];
    let options = question["options"].as_array().unwrap().iter();
    let options: Vec<&str> = options.map(|one| one["label"].as_str().unwrap()).collect();
    assert_eq!(options, ["奶酪", "火腿"], "{ask}");
    assert_eq!(
        json!([question["text"], question["multi"], question["other"]]),
        json!(["加哪些配料？", true, true])
    );
    let answers = json!([["火腿", "香菜 多放"]]);
    let answer = json!({ "id": term, "ask": ask["id"], "answers": answers });
    home.api("chat.answer", answer);
    desk.said(&term, "选了 火腿, 香菜 多放");
}

/// 人在程序的界面上停掉后台命令，记录里不写：画面上没有了就不算在干活。
#[test]
fn 随_kuai_提供的_agy_停掉了后台命令_不再算在干活() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "edits" }));
    desk.send(&term, "后台跑");
    desk.said(&term, "在后台了");
    let shown = || home.json(&["session", "show", &term]);
    let going = |want: bool| {
        home.wait_or(
            &format!("后台命令在跑：{want}"),
            || {
                let talk = &shown()["talk"];
                (talk["status"] == "idle" && (talk["jobs"] == true) == want).then_some(())
            },
            || format!("{}\n{}", shown(), json!(desk.items(&term))),
        )
    };
    going(true);
    // 画面上列着的一直算
    std::thread::sleep(Duration::from_secs(4));
    going(true);
    home.kuai(&["session", "keys", &term, "Ctrl+K"]);
    let since = Instant::now();
    going(false);
    // 没看画面的话，照进程核对要过 20 秒
    let took = since.elapsed();
    assert!(took < Duration::from_secs(15), "{took:?}");
}

/// 在程序的界面上停掉子代理，记录里当时不写：它自己报都停了，就不算在跑。
#[test]
fn 随_kuai_提供的_agy_停掉了子代理_照它报的不算在跑() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "edits" }));
    desk.send(&term, "派一个");
    desk.said(&term, "派了");
    let shown = || home.json(&["session", "show", &term]);
    let going = |want: bool| {
        home.wait_or(
            &format!("子代理在跑：{want}"),
            || ((shown()["talk"]["subs"] == true) == want).then_some(()),
            || shown().to_string(),
        )
    };
    going(true);
    std::thread::sleep(Duration::from_secs(3));
    going(true);
    home.kuai(&["session", "keys", &term, "Ctrl+L"]);
    let since = Instant::now();
    going(false);
    let took = since.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
}

/// 窗口窄，状态行放不下「自动接受修改」：临时改宽看着换。换完大小是原来的，没写着也知道是它。
#[test]
fn 随_kuai_提供的_agy_窗口窄得没写着权限模式_也换得了() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "plan" }));
    screens::resize_to(home, &term, 44, 30);
    let foot = |has: &str| {
        let screen = || home.kuai(&["session", "capture", &term, "--area", "screen"]);
        home.wait_or(has, || screen().contains(has).then_some(()), screen);
    };
    foot("plan · Gemini");
    for mode in ["edits", "supervised", "edits", "plan"] {
        home.api("chat.set", json!({ "id": term, "mode": mode }));
        Events::new(home, &term).info("mode", mode);
        let size = home.json(&["session", "show", &term]);
        assert_eq!((&size["cols"], &size["rows"]), (&json!(44), &json!(30)));
    }
    foot("plan · Gemini");
    // 人在终端里换成看不到的那种：不知道是哪种就空着，不写成原来的
    home.kuai(&["session", "keys", &term, "Shift+Tab", "Shift+Tab"]);
    let blank = |event: &Value| event["ev"] == "info" && event["mode"].is_null();
    Events::new(home, &term).until("模式空着", blank);
}

/// 命令有十几行的批准框比窗口高，程序只画最下面一屏：临时改高看全，全文照记录里的，答完大小还是原来的。停在上面时换了
/// 常驻进程，休眠前的权限模式也带回来。
#[test]
fn 随_kuai_提供的_agy_批准框比窗口高_看得全_停在上面重启也记得权限模式() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({ "mode": "edits" }));
    let rows = || home.kuai(&["session", "show", &term, "--json"]);
    let rows = || serde_json::from_str::<Value>(&rows()).unwrap()["rows"].as_u64();
    let was = rows().unwrap();
    assert!(was < 34, "{was}");
    let command: Vec<String> = (1..=12).map(|n| format!("echo row{n}")).collect();
    let asked = || {
        let events = Events::new(home, &term);
        desk.send(&term, "跑一长串");
        // 画面上只有头几行：和记录里的那一条对上，才看得到全文
        let ask = events.until("看全的提问", |event| {
            let choices = event["choices"].as_array().map_or(0, Vec::len);
            event["ev"] == "ask" && choices == 4 && event["item"].is_string()
        });
        let items = desk.items(&term);
        let item = items.iter().find(|item| item["id"] == ask["item"]);
        assert_eq!(item.unwrap()["command"], command.join("\n"), "{ask}");
        ask
    };
    let ask = asked();
    let kinds: Vec<&str> = (ask["choices"].as_array().unwrap().iter())
        .map(|one| one["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["allow", "session", "always", "deny"], "{ask}");
    let answer = json!({ "id": term, "ask": ask["id"], "choice": ask["choices"][0]["id"] });
    home.api("chat.answer", answer);
    desk.said(&term, "跑完了");
    home.talking(&term, "idle");
    assert_eq!(rows(), Some(was));
    let seen = std::fs::read_to_string(home.dir.join("rows.log")).unwrap();
    let seen: Vec<u64> = seen.lines().map(|row| row.parse().unwrap()).collect();
    assert!(seen.iter().any(|rows| *rows >= 34), "{seen:?}");
    assert_eq!(seen.last(), Some(&was), "{seen:?}");

    asked();
    home.talking(&term, "waiting");
    home.kuai(&["daemon", "stop", "--yes"]);
    home.kuai(&["daemon", "start"]);
    home.kuai(&["session", "wake", &term]);
    home.talking(&term, "idle");
    Events::new(home, &term).info("mode", "edits");
}

/// 脚本里写着跳过确认的：状态行上写的是别的模式，照样认得出它不会问，定时任务不把提示词交给它。
#[test]
fn 随_kuai_提供的_agy_脚本里写着跳过确认_定时任务不运行() {
    let Some(mut desk) = Desk::new() else { return };
    (desk.home.env).push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    let script = starts::skipping(&desk.home, &desk.command);
    let work = tasks::Work::at(desk.home);
    let add = ["preset", "add", "--name", "脚本", "--program", "agy"];
    (work.home).kuai(&[&add[..], &["--command", &script]].concat());
    for confirm in ["read-only", "accept-edits", "auto"] {
        let more = ["--preset", "脚本", "--prompt", "你好", "--confirm", confirm];
        work.add(confirm, &[&more[..], &["--trust", "yes"]].concat());
        let done = work.done(&work.start(confirm));
        assert_eq!(done["outcome"], "failed", "{confirm} {done:#}");
        let why = done["reason"].as_str().unwrap();
        assert!(why.contains("「需要确认时」未生效"), "{confirm} {why}");
    }
}

#[test]
fn 随_kuai_提供的_agy_休眠_归档_列表_搜索_接着说() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let term = desk.open("一", json!({}));
    let mode = |want: &str| Events::new(home, &term).info("mode", want);
    desk.send(&term, "记住这句");
    desk.said(&term, "收到：记住这句");
    mode("auto");
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    // 程序不在了，照记录看
    let kept = |term: &str| {
        let ask = json!({ "id": term, "before": 0, "limit": 100 });
        home.api("term.transcript", ask)["items"].to_string()
    };
    assert!(kept(&term).contains("收到：记住这句"));
    home.kuai(&["session", "wake", &term]);
    home.talking(&term, "idle");
    mode("auto");
    let pick = |want: &str| {
        home.api("chat.set", json!({ "id": term, "mode": want }));
        mode(want);
    };
    let nap = || {
        home.kuai(&["session", "sleep", &term]);
        home.kuai(&["session", "wake", &term]);
        home.talking(&term, "idle");
    };
    // 休眠前换过的，恢复后还是它，过一阵也不自己变。「自动」还不能用时换到它的，等得到
    for want in ["plan", "edits", "auto", "supervised"] {
        pick(want);
        nap();
        std::thread::sleep(LATE);
        mode(want);
    }
    pick("auto");
    // 刚恢复就换了别的：不被休眠前那种盖回去
    nap();
    pick("plan");
    std::thread::sleep(LATE);
    mode("plan");
    pick("supervised");
    desk.send(&term, "醒了");
    desk.said(&term, "收到：醒了");
    desk.said(&term, "收到：记住这句");
    let archive = home.archive(&term);
    assert!(kept(&format!("archive:{archive}")).contains("收到：醒了"));

    // 这个目录下有过的，和在全部对话里搜
    let ask = json!({ "program": "agy", "cwd": desk.code });
    let listed = home.api("conversations.list", ask);
    let [one] = &listed["sessions"].as_array().unwrap()[..] else {
        panic!("{listed}");
    };
    assert_eq!(one["title"], "记住这句", "{listed}");
    assert_eq!(one["ref"]["conversation"], CONVERSATION, "{listed}");
    let search = ["session", "search", "-q", "醒了", "--program", "agy"];
    assert_eq!(home.kuai(&search), CONVERSATION);

    // 归档时的权限模式也还是它，过一阵不自己变成「自动」
    let command = format!("{} --conversation {CONVERSATION}", desk.command);
    let next = home.go_on(&archive, &command, &desk.code);
    Events::new(home, &next).info("mode", "supervised");
    std::thread::sleep(LATE);
    Events::new(home, &next).info("mode", "supervised");
    home.kuai(&["session", "close", &next, "--yes"]);

    let next = desk.open("继续", json!({ "resume": CONVERSATION }));
    desk.said(&next, "收到：记住这句");
    desk.send(&next, "还在吗");
    desk.said(&next, "收到：还在吗");
}
