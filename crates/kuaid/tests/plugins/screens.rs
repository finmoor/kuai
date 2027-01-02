//! 画面不是平常样子的时候，在对话里照样能操作：屏幕矮、窄，程序画不全的确认框、选项面板；只给人看的一屏盖着
//! 输入框。前一种用假的 Claude Code（kuaid 的 `native::fake`）的全屏画法，画不下的和真的一样收起来；后一种的
//! 程序和插件都写在这里。

use super::*;

const COLS: u16 = 100;

fn resize(home: &Home, term: &str, rows: u16) {
    resize_to(home, term, COLS, rows);
}

/// 在 `term` 里换大小。这个接口不回话：看到会话的大小变了就行。
pub(super) fn resize_to(home: &Home, term: &str, cols: u16, rows: u16) {
    let ask = json!({ "term": term, "cols": cols, "rows": rows }).to_string();
    let mut child = (home.command().args(["api", "term.resize", &ask]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let size = || {
        let shown = home.json(&["session", "show", term]);
        (shown["cols"] == cols && shown["rows"] == rows).then_some(())
    };
    home.wait("换大小", size);
    let _ = child.kill();
    let _ = child.wait();
}

fn size(home: &Home, term: &str) -> u16 {
    let listed = home.json(&["session", "show", term]);
    listed["rows"].as_u64().unwrap() as u16
}

#[test]
fn 屏幕矮得画不全_确认框看得全答得了_能换模型和思考深度() {
    let Some(starts) = starts::Starts::new() else {
        return;
    };
    let home = &starts.home;
    home.write("fake/config/settings.json", r#"{"tui": "fullscreen"}"#);
    let steps: Vec<String> = (1..=60).map(|n| format!("step-{n:02}")).collect();
    let long = steps.join(" && ");
    let term = starts.open(
        &starts.command,
        &format!("run: {long} // run: {long} && last"),
    );
    let watch = Events::new(home, &term);
    // 记录里还没有这次调用时，命令是照屏幕上读的：折开的几行接回一行，一个字不差
    let full = |ask: &Value, command: &str| {
        if ask["item"].is_null() {
            assert_eq!(ask["what"]["command"], command, "{ask}");
        }
        assert_eq!(ask["choices"].as_array().unwrap().len(), 2, "{ask}");
        assert!(ask["terminal"].is_null(), "{ask}");
    };
    let answer = |ask: &Value, choice: &str| {
        let ask = json!({ "id": term, "ask": ask["id"], "choice": choice });
        home.api("chat.answer", ask);
    };
    let first = watch.asked();
    full(&first, &long);

    // 只剩几行了还是它，不再问一遍；答了以后，下一个在这么矮的屏幕上弹出来的也看得全
    resize(home, &term, 9);
    answer(&first, first["choices"][0]["id"].as_str().unwrap());
    let second = watch.asked();
    full(&second, &format!("{long} && last"));
    answer(&second, second["choices"][0]["id"].as_str().unwrap());
    home.talking(&term, "idle");
    let log = std::fs::read_to_string(home.dir.join("fake/config/acts.log")).unwrap();
    assert_eq!(log, format!("+ {long}\n+ {long} && last\n"));

    // 换模型：答过话的它再问一句；再矮，面板连指着的那项也看不见
    let set = |ask: Value| {
        let mut ask = ask;
        ask["id"] = json!(term);
        home.api("chat.set", ask);
    };
    set(json!({ "model": "haiku" }));
    let again = watch.asked();
    assert_eq!(again["title"], "Switch model?", "{again}");
    assert!(again["terminal"].is_null(), "{again}");
    answer(&again, again["choices"][0]["id"].as_str().unwrap());
    watch.info("model", "haiku");
    resize(home, &term, 6);
    set(json!({ "effort": "low" }));
    watch.info("effort", "low");
    set(json!({ "effort": "xhigh" }));
    watch.info("effort", "xhigh");
    home.talking(&term, "idle");
    assert_eq!(size(home, &term), 6, "都改回来了");
}

/// 一家 AI 程序，对话记在 `LAYER_LOG`。Ctrl+O 打开完整记录，里面按 `/` 找字，Esc 一层一层关；关掉以后先画
/// 一屏空的，清输入框时也是。输入框里能挪光标。屏幕矮的时候，确认框只画得出第一项。
const LAYER: &str = r#"
const fs = require("node:fs");
let last = 0, draft = [], at = 0, pasting = false, busy = false, helping = false, pick = -1;
const layers = [], OPTIONS = ["Yes", "Always", "No"];
const put = (role, text) => fs.appendFileSync(process.env.LAYER_LOG, JSON.stringify({ id: `${++last}`, role, text, time: Date.now() }) + "\n");
const answer = (text) => put("assistant", text);
const submit = () => {
  const text = draft.join("");
  (draft = []), (at = 0);
  if (!text) return;
  if (/^\/btw/.test(text)) {
    if (text !== "/btw") (wide = 1), (asked = text.slice(5)), (answering = asked === "没完" ? 1e9 : 3);
    side = true;
    return;
  }
  put("user", text);
  const stop = { 慢慢来: 1, 停两下: 2, 派出去: 99, 停不下: 99 }[text];
  helping = text === "派出去";
  if (stop) busy = stop;
  else if (text === "问我") pick = 0;
  else answer(`收到：${text}`);
};
const press = (key) => {
  if (/^\x1b\[20[01]~$/.test(key)) return void (pasting = key === "\x1b[200~");
  if (side) {
    if (key === "\t") wide = 2;
    if (key === "f") answer(`子任务：${asked}`);
    if (key === "f" || key === "\x1b") (side = false), (answering = 0);
  } else if (layers.length) {
    if (key === "/" && layers.length === 1) layers.push("FIND");
    if (key === "\x1b") layers.pop(), (blank = 4);
  } else if (pick >= 0) {
    pick = Math.min(Math.max(pick + ({ "\x1b[A": -1, "\x1b[B": 1 }[key] ?? 0), 0), OPTIONS.length - 1);
    if (key === "\r") answer(`选了：${OPTIONS[pick]}`), (pick = -1);
  } else if (key === "\x0f") layers.push("RECORD");
  else if (key === "\x1b[D") at = Math.max(at - 1, 0);
  else if (key === "\x0b") draft.splice(at), (blank = 4);
  else if (key === "\x15") draft.splice(0, at), (at = 0);
  else if (key === "\x1b") busy && --busy === 0 && answer("停下了");
  else if (key === "\r" && !pasting) submit();
  else if (key >= " " && key[0] !== "\x1b") draft.splice(at++, 0, key);
};

// 旁问盖在屏幕上，哪也不记。先收着，Tab 展开，屏幕不够高的还露不全
let side = false, asked = "", answering = 0, wide = 1;
const beside = () => {
  if (answering) return [`? ${asked}`, "  ...", "ASIDE"];
  const all = Array.from({ length: 60 }, (_, n) => `  - 第 ${n + 1} 条：${asked}`);
  const room = Math.min(wide === 1 ? 2 : process.stdout.rows - 3, all.length);
  const rest = wide === 1 ? " TAB" : room < all.length ? " MORE" : "";
  return [`? ${asked}`, ...all.slice(0, room), `ASIDE${rest}`];
};

let blank = 0;
const RULE = "─".repeat(40);
const body = () => {
  if (blank) return ["", "..."];
  if (side) return beside();
  if (layers.length) return ["· 第一句", "· 第二句", RULE, layers.join(" ")];
  if (pick >= 0 && process.stdout.rows < 10) return [`> ${OPTIONS[0]}`, "+2 more", "ASK"];
  if (pick >= 0) return ["Run it?", "", "npm test", "", ...OPTIONS.map((one, n) => `${n === pick ? ">" : " "} ${one}`), "", "ASK"];
  return [busy ? `${helping ? "helping" : "working"} ${busy}` : "", RULE, draft.join(""), RULE, "READY"];
};
const draw = () => process.stdout.write("\x1b[H\x1b[2J" + body().join("\r\n"));
const tick = () => {
  draw();
  if (blank) blank--, setTimeout(tick, 60);
  else if (answering) answering--, setTimeout(tick, 100);
};
process.stdout.write("\x1b[?1049h\x1b[?2004h");
draw();
process.stdout.on("resize", draw);
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (data) => {
  for (const key of data.match(/\x1b\[\d*[~A-Z]|[^]/g)) press(key);
  tick();
});
"#;

const LAYER_PLUGIN: (&str, &str) = (
    r#"
protocol = 4
name = "layer"
version = "0.1.0"
run = ["node", "main.js"]

[program]
id = "layer"
name = "Layer"
bins = ["layer"]

[agent]
for = "layer"

[[agent.group]]
id = "session"
features = [{ id = "locate" }, { id = "records" }]

[[agent.group]]
id = "screen"
features = [
  { id = "view" },
  { id = "act.send", by = "default", clear = "ctrl+k ctrl+u" },
  { id = "act.interrupt", by = "default", keys = ["esc", "esc"] },
  { id = "act.answer", by = "default" },
  { id = "act.aside", by = "default", words = ["/btw"], fork = "f" },
]
"#,
    r#"
const { Books } = require("./jsonl.js");
const { serve } = require("./kuai.js");

const books = new Books((items) => ({
  add({ id, role, text, time }) {
    items.info = { turn: 1 };
    items.open = role === "user";
    items.put({ id, turn: 1, at: time, status: "done", kind: role, text });
  },
}));

serve({
  "session.open": () => ({}),
  locate: () => ({ state: "bound", conversation: "c1", records: {}, sure: true }),
  "records.read": (ask) => books.read(process.env.LAYER_LOG, ask),

  view({ screen: { lines } }) {
    const rows = lines.map(({ text }) => text);
    const end = rows.findLastIndex((text) => text);
    const foot = rows[end] ?? "";
    // 看不出底下在不在干活，照实说
    if (foot.startsWith("RECORD")) return { screen: "terminal", busy: "unknown", ask: { state: "none" }, leave: "esc", hint: foot };
    if (foot.startsWith("ASIDE")) {
      const busy = rows[1] === "  ...";
      const aside = { ask: rows[0].slice(2), busy, rows: [1, end - 1], left: 2, folded: foot.endsWith("MORE"), expand: foot.endsWith("TAB") ? "tab" : "" };
      return { screen: "terminal", busy: "unknown", ask: { state: "none" }, leave: "esc", hint: foot, aside };
    }
    const cancel = { id: "cancel", kind: "cancel", label: "", key: "esc" };
    const shut = { state: "present", mark: "shut", kind: "dialog", title: "Run it?", complete: true, choices: [cancel] };
    if (foot === "ASK" && rows[end - 1] === "+2 more") return { screen: "terminal", folded: true, ask: shut };
    if (foot === "ASK") {
      const kinds = ["allow", "always", "deny"];
      const choices = rows.slice(end - 4, end - 1).map((text, n) => ({ id: kinds[n], kind: kinds[n], label: text.slice(2), selected: text[0] === ">" }));
      const nav = { prev: "up", next: "down", confirm: "enter" };
      return { screen: "ask", busy: "no", ask: { state: "present", mark: "run", kind: "approve", title: rows[0], body: [rows[2]], complete: true, about: "command", choices, nav } };
    }
    if (foot !== "READY") return { screen: "unknown" };
    const text = rows[end - 2];
    return {
      screen: "input",
      busy: rows[0] ? "yes" : "no",
      only_subtasks: rows[0].startsWith("helping"),
      can_send: true,
      draft: text ? { state: "text", text } : { state: "empty" },
      ask: { state: "none" },
    };
  },
});
"#,
);

#[test]
fn 盖着几层只给人看的屏幕_先一层层关掉再操作_看不出忙闲时照记录() {
    let Some(mut home) = Home::new() else { return };
    let command = fake_program(&mut home, "layer", LAYER);
    let log = home.write("layer.jsonl", "");
    home.env.push(("LAYER_LOG".into(), log.clone()));
    home.write("layer/plugin.toml", LAYER_PLUGIN.0);
    home.write("layer/main.js", LAYER_PLUGIN.1);
    for sdk in ["kuai.js", "jsonl.js"] {
        std::fs::copy(
            repo("plugins/sdk").join(sdk),
            home.dir.join("layer").join(sdk),
        )
        .unwrap();
    }
    let dir = home.dir.join("layer").to_string_lossy().into_owned();
    home.kuai(&["plugin", "add", &dir, "-q"]);
    home.kuai(&["plugin", "enable", "layer", "--yes"]);
    let term = home.kuai(&["session", "new", "-q", "--", &command]);
    home.talking(&term, "idle");
    let watch = Events::new(&home, &term);
    let said = || -> Vec<String> {
        let text = std::fs::read_to_string(&log).unwrap();
        (text.lines())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|one| one["role"] == "user")
            .map(|one| one["text"].as_str().unwrap().to_string())
            .collect()
    };
    // 现在盖着哪几层
    let cover = |keys: &[&str], want: &str| {
        home.kuai(&[&["session", "keys", &term], keys].concat());
        home.wait(want, || {
            let seen = home.api("talk.inspect", json!({ "id": term }));
            let mut all = seen.as_array().unwrap().iter();
            let own = all.find(|one| one["term"] == *term)?;
            (own["screen"]["hint"] == want).then_some(())
        });
    };
    let send = |text: &str| home.api("chat.send", json!({ "id": term, "text": text }));

    cover(&["Ctrl+O", "/"], "RECORD FIND");
    send("你好");
    home.wait("交到", || (said() == ["你好"]).then_some(()));
    home.talking(&term, "idle");

    // 终端里留着没发的字，光标停在中间：两头都清掉再写
    home.kuai(&["session", "send", &term, "--no-paste", "abc def"]);
    home.kuai(&["session", "keys", &term, "Left", "Left", "Left"]);
    home.wait("字画出来", || {
        let shown = home.kuai(&["session", "capture", &term, "--area", "screen"]);
        shown.contains("abc def").then_some(())
    });
    send("再来");
    home.wait("交到", || (said() == ["你好", "再来"]).then_some(()));

    // 干活时盖上：一直算在干活，关掉两层才打断
    send("慢慢来");
    home.talking(&term, "running");
    cover(&["Ctrl+O", "/"], "RECORD FIND");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        home.json(&["session", "show", &term])["talk"]["status"],
        "running"
    );
    home.kuai(&["session", "cancel", &term]);
    home.talking(&term, "idle");

    // 旁问：先展开、再拉高，读得全；读完关掉，不进对话。盖着别的时照样问得了
    let asides = || home.api("talk.inspect", json!({ "id": term }));
    let one = |id: &str| -> Value {
        let ask = json!({ "id": term, "act": "ask", "text": id });
        let sent = home.api("chat.aside", ask);
        assert_eq!(sent["after"], Value::Null, "{sent}");
        watch.aside(sent["aside"].as_str().unwrap())
    };
    cover(&["Ctrl+O", "/"], "RECORD FIND");
    let first = one("哪个函数？");
    let want: Vec<String> = (1..=60)
        .map(|n| format!("- 第 {n} 条：哪个函数？"))
        .collect();
    assert_eq!(first["answer"], want.join("\n"), "{first}");
    home.wait("关掉了", || {
        let seen = asides();
        let mut all = seen.as_array().unwrap().iter();
        let own = all.find(|one| one["term"] == *term)?;
        (own["screen"]["kind"] == "input").then_some(())
    });
    assert_eq!(said().len(), 3, "不进对话");
    // 照平常发话写的也是旁问，命令行等到的是答案
    let told = home.kuai(&["session", "send", &term, "--wait", "/btw 第二个"]);
    assert!(told.starts_with("- 第 1 条：第二个\n"), "{told}");
    // 干活时也能问，不打断
    send("慢慢来");
    home.talking(&term, "running");
    one("在干嘛");
    home.talking(&term, "running");
    home.kuai(&["session", "cancel", &term]);
    home.talking(&term, "idle");
    // 还在答的时候照常发话：等它答完，两边都不丢
    let before = said().len();
    let sent = json!({ "id": term, "act": "ask", "text": "又一个" });
    let sent = home.api("chat.aside", sent);
    send("别丢");
    assert_eq!(said().len(), before + 1);
    let kept = watch.aside(sent["aside"].as_str().unwrap());
    assert!(
        kept["answer"].as_str().unwrap().contains("又一个"),
        "{kept}"
    );
    home.talking(&term, "idle");
    // 交给子任务的是最新的一条
    home.api("chat.aside", json!({ "id": term, "act": "fork" }));
    home.wait("交给子任务", || {
        let text = std::fs::read_to_string(&log).unwrap();
        text.contains("子任务：又一个").then_some(())
    });
    home.talking(&term, "idle");

    // 矮屏幕上只剩一项的确认框：看得全，没有快捷键的挪过去选
    resize(&home, &term, 8);
    send("问我");
    let ask = watch.asked();
    assert_eq!(ask["what"]["command"], "npm test", "{ask}");
    let ids: Vec<&Value> = (ask["choices"].as_array().unwrap().iter())
        .map(|one| &one["id"])
        .collect();
    assert_eq!(ids, ["allow", "always", "deny"]);
    let chosen = json!({ "id": term, "ask": ask["id"], "choice": "deny" });
    home.api("chat.answer", chosen);
    home.wait("答了", || {
        let text = std::fs::read_to_string(&log).unwrap();
        text.contains("选了：No").then_some(())
    });
    home.talking(&term, "idle");
    assert_eq!(size(&home, &term), 8, "改回来了");

    // 清单里写了两下的：按一下还没停就再按一下。怎么按都不停的报错
    send("停两下");
    home.talking(&term, "running");
    home.kuai(&["session", "cancel", &term]);
    home.talking(&term, "idle");
    // 只剩子任务在跑的：一下都不按
    send("派出去");
    home.talking(&term, "running");
    let helping = home.fails(&["session", "cancel", &term]);
    assert!(helping.contains("仅子任务在运行"), "{helping}");
    let shown = home.kuai(&["session", "capture", &term, "--area", "screen"]);
    assert!(shown.contains("helping 99"), "{shown}");
    send("停不下");
    home.talking(&term, "running");
    let still = home.fails(&["session", "cancel", &term]);
    assert!(still.contains("程序未停止"), "{still}");
}

/// 四种权限模式，Shift+Tab 换下一种。
const MODES: &str = r#"
const names = ["default", "edits", "auto", "plan"];
let at = 0;
const draw = () => process.stdout.write("\x1b[H\x1b[2J" + `READY ${names[at]}`);
draw();
process.stdin.setRawMode(true);
process.stdin.on("data", (data) => {
  if (data.includes("\x1b[Z")) at = (at + 1) % names.length;
  draw();
});
"#;

/// 以完全访问启动的：除了规划都读成它。
const MODES_PLUGIN: (&str, &str) = (
    r#"
protocol = 4
name = "modes"
version = "0.1.0"
run = ["node", "main.js"]

[program]
id = "modes"
name = "Modes"
bins = ["modes"]

[agent]
for = "modes"

[[agent.group]]
id = "session"
features = [{ id = "locate" }]

[[agent.group]]
id = "screen"
features = [
  { id = "view" },
  { id = "option:mode", by = "default", cycle = "shift+tab", order = ["supervised", "edits", "auto", "plan"] },
]
"#,
    r#"
const { serve } = require("./kuai.js");

serve({
  "session.open": () => ({}),
  locate: () => ({ state: "bound", conversation: "c1", sure: true }),
  view({ screen: { lines } }) {
    const mode = /^READY (\w+)$/.exec(lines[0].text)?.[1];
    if (!mode) return { screen: "unknown" };
    return { screen: "input", busy: "no", can_send: true, draft: { state: "empty" }, ask: { state: "none" }, status: { mode: mode === "plan" ? "plan" : "full" } };
  },
});
"#,
);

#[test]
fn 几档权限模式读成一样的_照样轮得过去_没有的转一圈就报() {
    let Some(mut home) = Home::new() else { return };
    let command = fake_program(&mut home, "modes", MODES);
    home.write("modes/plugin.toml", MODES_PLUGIN.0);
    home.write("modes/main.js", MODES_PLUGIN.1);
    let sdk = repo("plugins/sdk").join("kuai.js");
    std::fs::copy(sdk, home.dir.join("modes/kuai.js")).unwrap();
    let dir = home.dir.join("modes").to_string_lossy().into_owned();
    home.kuai(&["plugin", "add", &dir, "-q"]);
    home.kuai(&["plugin", "enable", "modes", "--yes"]);
    let term = home.kuai(&["session", "new", "-q", "--", &command]);
    home.talking(&term, "idle");
    let shown = || home.kuai(&["session", "capture", &term, "--area", "screen"]);
    let set = |mode: &str| json!({ "id": term, "mode": mode }).to_string();

    home.kuai(&["api", "chat.set", &set("plan")]);
    assert_eq!(shown().trim(), "READY plan");
    home.kuai(&["api", "chat.set", &set("full")]);
    assert_eq!(shown().trim(), "READY default");
    let missing = home.fails(&["api", "chat.set", &set("auto")]);
    assert!(missing.contains("需在启动会话时选择"), "{missing}");
}

/// 会话跟到程序改文件的那个工作树；工作树删了，退回会话开在的目录。
#[test]
fn 跟着的工作树删掉以后_退回开在的目录() {
    let Some(starts) = starts::Starts::new() else {
        return;
    };
    let home = &starts.home;
    let code = Path::new(&starts.code);
    git(code, &["init", "-q", "-b", "main"]);
    let commit = ["commit", "-q", "--allow-empty", "-m", "开头"];
    git(code, &commit);
    let side = home.dir.join("side");
    let tree = ["worktree", "add", "-q", "-b", "side"];
    git(code, &[&tree[..], &[&side.to_string_lossy()]].concat());

    let file = side.join("a.txt").to_string_lossy().replace('\\', "/");
    let term = starts.open(&starts.command, &format!("touch {file}"));
    let watch = Events::new(home, &term);
    let work = |event: &Value| match event["ev"].as_str() {
        Some("snapshot") => event["info"]["work"].as_str().map(str::to_string),
        Some("info") => Some(event["work"].as_str().unwrap_or_default().to_string()),
        _ => None,
    };
    watch.until("跟到工作树", |event| {
        work(event).is_some_and(|dir| dir.ends_with("side"))
    });
    git(
        code,
        &["worktree", "remove", "--force", &side.to_string_lossy()],
    );
    home.kuai(&["session", "send", &term, "接着做", "--enter"]);
    watch.until("退回来", |event| {
        work(event).is_some_and(|dir| dir.is_empty())
    });
}
