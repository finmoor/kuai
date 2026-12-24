// node --test plugins/extra/codebuddy/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { Books } = require("./jsonl.js");
const { codes } = require("./kuai.js");
const { notifications, plan, requests } = require("./main.js");
const { reader, single, title } = require("./records.js");
const sessions = require("./sessions.js");
const { view } = require("./view.js");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "codebuddy-agent-"));
}

const T0 = Date.UTC(2026, 0, 1);
const at = (seconds) => T0 + seconds * 1000;
const user = (id, text, seconds) => ({ id, timestamp: at(seconds), type: "message", role: "user", content: [{ type: "input_text", text }], cwd: "/work/demo" });
const call = (id, callId, name, args, seconds) => ({ id, timestamp: at(seconds), type: "function_call", callId, name, arguments: JSON.stringify(args), providerData: { model: "acme-big" } });
const result = (id, callId, name, status, text, seconds, shown) => ({
  id,
  timestamp: at(seconds),
  type: "function_call_result",
  callId,
  name,
  status,
  output: { type: "text", text },
  ...(shown === undefined ? {} : { providerData: { toolResult: { renderer: { type: "text", value: shown } } } }),
});
const assistant = (id, text, seconds) => ({ id, timestamp: at(seconds), type: "message", role: "assistant", status: "completed", content: [{ type: "output_text", text }], providerData: { model: "acme-big", usage: { totalTokens: 1200 } } });

function write(file, entries) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, entries.map((entry) => JSON.stringify(entry)).join("\n") + (entries.length ? "\n" : ""));
  return file;
}

test("录下来的每一屏都认成原来的结果", () => {
  const root = path.join(__dirname, "samples");
  let count = 0;
  for (const version of fs.readdirSync(root)) {
    for (const name of fs.readdirSync(path.join(root, version))) {
      const sample = JSON.parse(fs.readFileSync(path.join(root, version, name), "utf8"));
      assert.deepEqual(view(sample.screen), sample.view, `${version}/${name}`);
      count += 1;
    }
  }
  assert.ok(count > 0);
});

test("确认框的上边滚出去了：不出记号", () => {
  const sample = JSON.parse(fs.readFileSync(path.join(__dirname, "samples/2.191.3/ask-box.json"), "utf8"));
  const top = sample.screen.lines.findIndex((line) => line.text.startsWith("╭"));
  sample.screen.lines = sample.screen.lines.slice(top + 1);
  const seen = view(sample.screen);
  assert.deepEqual([seen.screen, seen.ask.state, seen.ask.complete, seen.ask.mark], ["ask", "unknown", false, undefined]);
  assert.deepEqual(seen.ask.choices.map((choice) => [choice.kind, choice.key]), [["allow", "1"], ["session", "2"], ["deny", "3"]]);
});

test("确认框：没见过的第二个「Yes」不当成批准这一次，照原话显示", () => {
  const sample = JSON.parse(fs.readFileSync(path.join(__dirname, "samples/2.191.3/ask-box.json"), "utf8"));
  const line = sample.screen.lines.find((one) => one.text.includes("2. Yes, and don't ask again"));
  line.text = line.text.replace("Yes, and don't ask again this session (shift + tab)", "Yes, open the gates".padEnd(51));
  const seen = view(sample.screen).ask.choices.map((choice) => [choice.kind, choice.label]);
  assert.deepEqual(seen.slice(0, 2), [["allow", "Yes"], ["other", "Yes, open the gates"]]);
});

/** 读一次 `file`：同一个 `books` 接着上次的。 */
const books = new Books(reader);
const read = (file, ask = {}) => books.read(file, { mode: "open", ...ask });

test("记录：直接调的工具、REPL 里调的、往后追只给变了的", async () => {
  const file = write(path.join(scratch(), "s1.jsonl"), [
    user("u0", '<system-reminder data-role="command-caveat">Caveat</system-reminder>', 0),
    user("u00", "<command-name>/model</command-name>", 0),
    user("u1", "跑一下", 1),
    { id: "r1", timestamp: at(2), type: "reasoning", content: [], rawContent: [{ type: "reasoning_text", text: "想一想" }], providerData: { model: "acme-big" } },
    call("c1", "k1", "Bash", { command: "echo hi", description: "say hi" }, 2),
  ]);
  const first = await read(file);
  // 程序里运行的命令不算人说的话
  assert.deepEqual(first.items.map((item) => [item.kind, item.status]), [["user", "done"], ["reasoning", "done"], ["command", "running"]]);
  assert.deepEqual([first.open_turn, first.info.model], [true, "acme-big"]);

  fs.appendFileSync(file, [
    result("x1", "k1", "Bash", "completed", "Stdout: hi\nExit Code: 0", 3, "\u001b[38;2;1;2;3mhi\u001b[39m"),
    call("c2", "k2", "REPL", { code: 'return await Write({ file_path: "note.txt", content: "hello" });', description: "write it" }, 4),
    result("x2", "k2", "REPL", "completed", JSON.stringify({ result: "Successfully created", stdout: "", stderr: "" }), 5),
    call("c3", "k3", "REPL", { code: "const a = await Read({file_path: 'a'}); return a.length;", description: "count" }, 6),
    result("x3", "k3", "REPL", "completed", JSON.stringify({ result: { stdout: "12\n", stderr: "" }, stdout: "", stderr: "" }), 7),
    assistant("a1", "好了", 8),
    { id: "m1", timestamp: at(9), type: "turn-metrics", durationMs: 8000 },
  ].map((entry) => JSON.stringify(entry)).join("\n") + "\n");
  const more = await read(file, { mode: "tail", gen: first.gen, tail: first.tail });
  assert.deepEqual(more.items.map((item) => [item.kind, item.rev]), [["command", 2], ["edit", 1], ["tool", 1], ["assistant", 1], ["turn", 1]]);
  // 程序自己画的那段字去掉颜色
  assert.deepEqual([more.items[0].output, more.items[0].status], ["hi", "done"]);
  assert.deepEqual([more.items[1].files[0].path, more.items[1].files[0].op, more.items[1].output], ["note.txt", "add", "Successfully created"]);
  // 调了几个工具的 REPL：照原样出，标题是它的说明
  assert.deepEqual([more.items[2].name, more.items[2].target, more.items[2].output], ["REPL", "count", "12"]);
  assert.deepEqual([more.items[4].stop, more.items[4].ms, more.open_turn], ["done", 8000, false]);
  assert.equal(title(file), "跑一下");
});

test("记录：人拒绝了一次调用，这一轮就停下", async () => {
  const made = await read(write(path.join(scratch(), "s1.jsonl"), [
    user("u1", "删掉它", 1),
    call("c1", "k1", "Bash", { command: "rm -rf x" }, 2),
    result("x1", "k1", "Bash", "incomplete", "The user declined this tool use. The tool use was rejected", 3),
    { id: "t1", timestamp: at(4), type: "ai-title", aiTitle: "Remove x" },
  ]));
  assert.deepEqual(made.items.map((item) => [item.kind, item.status]), [["user", "done"], ["command", "declined"], ["turn", "done"]]);
  assert.deepEqual([made.items[2].stop, made.open_turn, made.items[1].output], ["interrupted", false, ""]);
});

test("REPL 的代码只调一个工具时读出工具名和参数", () => {
  assert.deepEqual(single('return await Bash({ command: "echo hi" });'), { name: "Bash", args: { command: "echo hi" } });
  assert.equal(single("const a = await Read({file_path: 'a'}); return a;"), null);
  // 字符串里有像键的写法：读不出就不拆
  assert.equal(single('return await Bash({ command: "echo a, b: c" });'), null);
});

test("会话存在哪、这次运行连着哪个", () => {
  const home = scratch();
  const env = { CODEBUDDY_CONFIG_DIR: home };
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const dir = path.join(home, "projects", process.platform === "win32" ? "C-work-demo" : "work-demo");
  assert.equal(sessions.sessionDir(cwd, env), dir);
  // 已经有的目录照它（程序自己起的名字，大小写、符号可以不一样）
  const real = path.join(home, "projects", process.platform === "win32" ? "c-work-demo" : "-work-demo");
  const started = at(100);
  write(path.join(real, "old.jsonl"), [user("u1", "以前的", 1)]);
  fs.utimesSync(path.join(real, "old.jsonl"), new Date(at(2)), new Date(at(2)));
  assert.equal(sessions.sessionDir(cwd, env), real);

  const run = { cwd, argv: ["codebuddy"], env, pid: 4242, started, fresh: 0 };
  // 以前的对话不是这次运行的
  assert.equal(sessions.locate(run), null);
  // 启动时指定了会话号：认得；文件在不在都算
  const named = { ...run, argv: ["codebuddy", "--session-id", "mine"] };
  assert.deepEqual(sessions.locate(named), { file: "", id: "mine", sure: true });
  const mine = write(path.join(real, "mine.jsonl"), []);
  assert.deepEqual(sessions.locate(named), { file: mine, id: "mine", sure: true });
  // 进程登记的会话号比参数里的准
  write(path.join(real, "kept.jsonl"), [{ ...user("u1", "接着说", 101), cwd }]);
  write(path.join(home, "sessions", "4242.json"), [{ pid: 4242, sessionId: "kept" }]);
  assert.equal(sessions.locate(named).id, "kept");
  // 旧版本登记的不是会话号
  write(path.join(home, "sessions", "4242.json"), [{ pid: 4242, sessionId: "interactive-4242" }]);
  assert.equal(sessions.locate(named).id, "mine");
  // 在程序里新开了对话：新建的那个；别的进程登记着的不算
  write(mine, [{ ...user("u1", "先说一句", 102), cwd }]);
  const next = write(path.join(real, "next.jsonl"), [{ ...user("u1", "<command-name>/clear</command-name>", 200), cwd }]);
  write(path.join(real, "theirs.jsonl"), [{ ...user("u1", "别人的", 201), cwd }]);
  write(path.join(home, "sessions", "77.json"), [{ pid: 77, sessionId: "theirs" }]);
  assert.deepEqual(sessions.locate({ ...named, fresh: at(201) }), { file: next, id: "next", sure: true });
});

test("列出对话：没说过话的不列，凑够一页接着往后", async () => {
  const env = { CODEBUDDY_CONFIG_DIR: scratch() };
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const dir = sessions.sessionDir(cwd, env);
  for (const [name, text] of [["d", "丁"], ["c", "<command-name>/model</command-name>"], ["b", "乙"], ["a", ""]]) {
    const file = write(path.join(dir, `${name}.jsonl`), text ? [{ ...user("u1", text, 1), cwd }] : []);
    fs.utimesSync(file, new Date(at(name.charCodeAt(0))), new Date(at(name.charCodeAt(0))));
  }
  const page = (after) => requests["sessions.list"]({ ctx: { cwd, env, program: "codebuddy" }, limit: 1, after });
  const first = page();
  assert.deepEqual(first.sessions.map((one) => one.title), ["丁"]);
  const second = page(first.next);
  assert.deepEqual(second.sessions.map((one) => one.title), ["乙"]);
  assert.deepEqual(page(second.next), { sessions: [] });
});

test("在存着的全部对话里找字：几套配置存在同一处的只看一遍", async () => {
  const home = scratch();
  const file = write(path.join(home, "projects", "work-demo", "s1.jsonl"), [user("u1", "失败要重试", 1), assistant("a1", "加了 Retry", 2)]);
  write(path.join(home, "projects", "work-other", "s2.jsonl"), [user("u1", "看看", 1), call("c1", "c1", "Bash", { command: "grep 重试" }, 2)]);
  const other = path.join(scratch(), "again");
  fs.symlinkSync(home, other, "junction");
  const ctxs = [{ env: { CODEBUDDY_CONFIG_DIR: home }, program: "codebuddy" }, { env: { CODEBUDDY_CONFIG_DIR: other }, program: "codebuddy" }];
  const find = (query) => requests["sessions.search"]({ ctxs, query, limit: 10, ms: 60000 });
  const { sessions: found } = await find("重试");
  assert.deepEqual(found.map(({ ref, title }) => [ref, title]), [
    [{ program: "codebuddy", conversation: "s1", origin: { config_dir: home, cwd: "/work/demo" }, records: { file, dir: path.dirname(file) } }, "失败要重试"],
  ]);
  assert.deepEqual(found[0].hits, [{ item: "u1", role: "user", text: "失败要重试" }]);
  assert.equal((await find("retry")).sessions[0].hits[0].role, "assistant");
});

test("预设用了另一套配置：没在跑的对话照那一套找", async () => {
  const home = scratch();
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const env = { CODEBUDDY_CONFIG_DIR: home };
  const file = write(path.join(sessions.sessionDir(cwd, env), "s9.jsonl"), [{ ...user("u1", "在另一套里", 1), cwd }]);
  const { origin } = requests["config.resolve"]({ ctx: { cwd, env } });
  assert.deepEqual(origin, { config_dir: home, cwd });
  const ref = { conversation: "s9", origin };
  assert.equal(requests["handoff.path"]({ ref }).path, file);
  assert.equal((await requests["records.read"]({ ref, mode: "open" })).items[0].text, "在另一套里");
});

test("在同一个终端里退出再启动：上一次的关闭晚到，不动新的", async () => {
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const env = { CODEBUDDY_CONFIG_DIR: scratch() };
  const dir = sessions.sessionDir(cwd, env);
  write(path.join(dir, "one.jsonl"), [{ ...user("u1", "第一次", 1), cwd }]);
  write(path.join(dir, "two.jsonl"), [{ ...user("u1", "第二次", 2), cwd }]);
  const at = (run) => ({ session: "t1", run, bind: 1, serve: 1 });
  const open = (run, id) => requests["session.open"]({ at: at(run), group: "session", ctx: { cwd, env }, argv: ["codebuddy", "--session-id", id] });
  const read = async (run) => (await requests["records.read"]({ at: at(run), mode: "open" })).items[0].text;
  open(1, "one");
  assert.equal(await read(1), "第一次");
  open(2, "two");
  notifications["session.close"]({ at: at(1), group: "session" });
  assert.equal(await read(2), "第二次");
  // 过期的、关了的都回「过期」
  const stale = { code: codes.STALE };
  await assert.rejects(read(1), stale);
  open(1, "one");
  assert.equal(await read(2), "第二次");
  notifications["session.close"]({ at: at(2), group: "session" });
  await assert.rejects(read(2), stale);
});

test("启动、恢复的参数表", () => {
  const made = plan({ ctx: { argv: [] }, options: { model: "acme-big", effort: "low", mode: "edits", speed: "fast" } }, false);
  assert.deepEqual(made.argv.slice(0, 2), ["codebuddy", "--session-id"]);
  assert.equal(made.conversation, made.argv[2]);
  assert.deepEqual(made.argv.slice(3), ["--model", "acme-big", "--effort", "low", "--permission-mode", "acceptEdits"]);
  assert.deepEqual(made.with_prompt.argv.slice(-2), ["--", "{prompt}"]);
  assert.deepEqual(made.refused.map((one) => one.option), ["speed"]);

  const back = plan({ ctx: { argv: ["codebuddy", "--verbose"] }, ref: { conversation: "s9" } }, true);
  assert.deepEqual(back.argv, ["codebuddy", "--verbose", "--resume", "s9"]);
  assert.equal(back.conversation, "s9");
});

test("在运行环境里起：指定会话号，带上配置目录；命令里写着接哪个对话的不再指定", () => {
  const dir = path.join(scratch(), "own");
  const ask = { ctx: { cwd: "/work/demo", env: { CODEBUDDY_CONFIG_DIR: dir } }, runner: { key: "k1", cwd: "/work/demo" } };
  const fresh = plan({ ...ask, conversation: "c1" }, false);
  assert.deepEqual([fresh.argv, fresh.conversation], [["codebuddy", "--session-id", "c1"], "c1"]);
  assert.deepEqual(fresh.mounts, [{ path: dir, mode: "rw", kind: "config" }]);
  assert.ok(fs.existsSync(dir));
  const again = plan({ ...ask, ctx: { ...ask.ctx, argv: ["codebuddy", "--continue"] } }, false);
  assert.deepEqual([again.argv, again.conversation], [["codebuddy", "--continue"], undefined]);
  assert.equal(plan({ ctx: ask.ctx }, false).mounts, undefined);
});
