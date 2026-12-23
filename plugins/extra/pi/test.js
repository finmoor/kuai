// node --test plugins/extra/pi/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { Books } = require("./jsonl.js");
const { codes } = require("./kuai.js");
const { modelsOf, notifications, plan, requests } = require("./main.js");
const { image, reader, said, title } = require("./records.js");
const sessions = require("./sessions.js");
const { marker, view } = require("./view.js");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "pi-agent-"));
}

/** 写一份会话文件：`entries` 接在头后面。 */
function write(dir, id, cwd, created, entries) {
  const stamp = new Date(created).toISOString();
  const file = path.join(dir, `${stamp.replace(/[:.]/g, "-")}_${id}.jsonl`);
  const head = { type: "session", version: 3, id, timestamp: stamp, cwd };
  fs.writeFileSync(file, [head, ...entries].map((entry) => JSON.stringify(entry)).join("\n") + "\n");
  return file;
}

const at = (seconds) => new Date(Date.UTC(2026, 0, 1, 0, 0, seconds)).toISOString();
const user = (id, parentId, text, seconds) => ({ type: "message", id, parentId, timestamp: at(seconds), message: { role: "user", content: [{ type: "text", text }] } });
const assistant = (id, parentId, content, stopReason, seconds) => ({ type: "message", id, parentId, timestamp: at(seconds), message: { role: "assistant", content, stopReason, usage: { totalTokens: 1200 } } });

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

test("模型列表：只认表里的行，没有模型时的说明不算", () => {
  const table = "provider  model  context  max-out  thinking  images\nacme      big    200K     32K      yes       no    \nacme      small  8K       4K       no        no    \n";
  const models = modelsOf(table, { defaultProvider: "acme", defaultModel: "small", defaultThinkingLevel: "low" });
  assert.deepEqual(models.map((one) => [one.id, one.effort, one.default]), [["acme/big", "low", false], ["acme/small", "", true]]);
  const help = "No models available. Use /login or set an API key. See:\n  /opt/my tools/pi/docs/providers.md\n  /opt/my tools/pi/docs/models.md\n";
  assert.deepEqual(modelsOf(help, {}), []);
  assert.deepEqual(modelsOf("", {}), []);
});

test("人敲的字里有 cancel 不当成面板", () => {
  const sample = JSON.parse(fs.readFileSync(path.join(__dirname, "samples/1.2.0/draft.json"), "utf8"));
  const row = sample.screen.lines.findIndex((line) => line.text === sample.view.draft.text);
  sample.screen.lines[row] = { ...sample.screen.lines[row], text: "press esc to cancel" };
  const seen = view(sample.screen);
  assert.equal(seen.screen, "input");
  assert.equal(seen.draft.text, "press esc to cancel");
});

/** 读一次 `file`：同一个 `books` 接着上次的。 */
const books = new Books(reader);
const read = (file, ask = {}) => books.read(file, { mode: "open", ...ask });
const lines = (entries) => entries.map((entry) => JSON.stringify(entry)).join("\n") + "\n";
const answer = (id, parentId, toolCallId, content, seconds) => ({ type: "message", id, parentId, timestamp: at(seconds), message: { role: "toolResult", toolCallId, content, isError: false } });

test("记录：一轮里的思考、调用、结果、回答；往后追只给变了的", async () => {
  const file = write(scratch(), "s1", "/work/demo", Date.UTC(2026, 0, 1), [
    { type: "model_change", id: "m1", parentId: null, timestamp: at(0), provider: "acme", modelId: "big" },
    { type: "thinking_level_change", id: "m2", parentId: "m1", timestamp: at(0), thinkingLevel: "low" },
    user("u1", "m2", "跑一下", 1),
    assistant("a1", "u1", [{ type: "thinking", thinking: "想一想" }, { type: "toolCall", id: "c1", name: "bash", arguments: { command: "echo hi" } }], "toolUse", 2),
  ]);
  const first = await read(file);
  assert.deepEqual(first.items.map((item) => [item.kind, item.status]), [["user", "done"], ["reasoning", "done"], ["command", "running"]]);
  assert.deepEqual([first.open_turn, first.info.model, first.info.effort], [true, "acme/big", "low"]);

  // 结果和回答写进来：调用那一条改了（修订号加一），多出回答和一轮结束
  fs.appendFileSync(file, lines([answer("r1", "a1", "c1", [{ type: "text", text: "hi\n" }], 3), assistant("a2", "r1", [{ type: "text", text: "好了" }], "stop", 4)]));
  const more = await read(file, { mode: "tail", gen: first.gen, tail: first.tail });
  assert.deepEqual(more.items.map((item) => [item.kind, item.rev]), [["command", 2], ["assistant", 1], ["turn", 1]]);
  assert.deepEqual([more.items[0].output, more.items[0].status, more.items[2].stop, more.items[2].ms], ["hi\n", "done", "done", 3000]);
  assert.equal(more.open_turn, false);
});

test("记录：打断的这一轮里没等到结果的调用算停下了", async () => {
  const call = (id) => ({ type: "toolCall", id, name: "bash", arguments: { command: "sleep 9" } });
  const file = write(scratch(), "s1", "/work/demo", Date.UTC(2026, 0, 1), [user("u1", null, "跑一下", 1), assistant("a1", "u1", [call("c1"), call("c2")], "toolUse", 2), answer("r1", "a1", "c1", [], 3)]);
  assert.deepEqual((await read(file)).items.map((item) => item.status), ["done", "done", "running"]);
  fs.appendFileSync(file, lines([user("u2", "r1", "算了", 4)]));
  const { items } = await read(file);
  assert.deepEqual(items.map((item) => [item.kind, item.status]), [["user", "done"], ["command", "done"], ["command", "stopped"], ["turn", "done"], ["user", "done"]]);
  assert.equal(items[3].stop, "interrupted");
});

test("记录里的图：人附的、read 读出来的，要看时再取", async () => {
  const picture = (data) => ({ type: "image", data, mimeType: "image/png" });
  const file = write(scratch(), "s1", "/work/demo", Date.UTC(2026, 0, 1), [
    { ...user("u1", null, "", 1), message: { role: "user", content: [{ type: "text", text: "看这两张" }, picture("AAAA"), picture("BBBB")] } },
    assistant("a1", "u1", [{ type: "toolCall", id: "c1", name: "read", arguments: { path: "shot.png" } }], "toolUse", 2),
    answer("r1", "a1", "c1", [{ type: "text", text: "Read image file [image/png]" }, picture("CCCC")], 3),
    assistant("a2", "r1", [{ type: "text", text: "看到了" }], "stop", 4),
  ]);
  const { items } = await read(file);
  const png = (id) => ({ id, mime: "image/png" });
  assert.deepEqual(items.map((item) => item.images), [[png("u1#0"), png("u1#1")], [png("r1#0")], undefined, undefined]);
  assert.deepEqual(await image(file, "u1#1"), { mime: "image/png", data: "BBBB" });
  assert.deepEqual(await image(file, "r1#0"), { mime: "image/png", data: "CCCC" });
  for (const none of ["u1#2", "u1", "zz#0", "a2#0"]) assert.equal(await image(file, none), null, none);
});

test("记录：回到前面另起一支，换一代", async () => {
  const file = write(scratch(), "s1", "/work/demo", Date.UTC(2026, 0, 1), [user("u1", null, "第一句", 1), assistant("a1", "u1", [{ type: "text", text: "甲" }], "stop", 2), user("u2", "a1", "第二句", 3)]);
  const first = await read(file);
  assert.equal(first.items.length, 4);
  // 新的一条接在第一轮的回答下面：现在这一支不带「第二句」
  fs.appendFileSync(file, lines([user("u3", "a1", "换个问法", 4)]));
  const stale = await read(file, { mode: "tail", gen: first.gen, tail: first.tail });
  assert.notEqual(stale.gen, first.gen);
  assert.equal(stale.items.length, 0);
  assert.deepEqual((await read(file)).items.filter((item) => item.kind === "user").map((item) => item.text), ["第一句", "换个问法"]);
});

test("标题：第一句话；附着大图的也读得到", async () => {
  const picture = { type: "image", data: "A".repeat(300_000), mimeType: "image/png" };
  const file = write(scratch(), "s1", "/work/demo", Date.UTC(2026, 0, 1), []);
  assert.equal(await title(file), "");
  fs.appendFileSync(file, lines([{ ...user("u1", null, "", 1), message: { role: "user", content: [picture, { type: "text", text: "看这张\n第二行" }] } }]));
  assert.equal(await title(file), "看这张");
});

test("会话存在哪、这次运行连着哪个", () => {
  const home = scratch();
  const env = { PI_CODING_AGENT_DIR: home };
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const name = process.platform === "win32" ? "--C--work-demo--" : "--work-demo--";
  assert.equal(sessions.sessionDir(cwd, [], env), path.join(home, "sessions", name));
  // 另指了目录的：参数、变量、`cwd` 里的设置、配置目录里的设置，先写的优先
  assert.equal(sessions.movedTo(cwd, [], env), "");
  const here = scratch();
  const setting = (dir, sessionDir) => {
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, "settings.json"), JSON.stringify({ sessionDir }));
  };
  setting(home, "~/talks");
  assert.equal(sessions.sessionDir(here, [], env), path.join(os.homedir(), "talks"));
  setting(path.join(here, ".pi"), "talks");
  assert.equal(sessions.sessionDir(here, [], env), path.join(here, "talks"));
  const moved = { ...env, PI_CODING_AGENT_SESSION_DIR: path.join(home, "moved") };
  assert.equal(sessions.sessionDir(here, [], moved), path.join(home, "moved"));
  assert.equal(sessions.sessionDir(here, ["pi", "--session-dir", "~/flat"], moved), path.join(os.homedir(), "flat"));
  fs.unlinkSync(path.join(home, "settings.json"));

  const dir = sessions.sessionDir(cwd, [], env);
  fs.mkdirSync(dir, { recursive: true });
  const started = Date.UTC(2026, 0, 2);
  const run = { cwd, argv: ["pi"], env, started, fresh: 0 };
  // 以前的对话不是这次运行的
  write(dir, "old", cwd, started - 60000, []);
  fs.utimesSync(path.join(dir, fs.readdirSync(dir)[0]), new Date(started - 50000), new Date(started - 50000));
  assert.equal(sessions.locate(run), null);
  // 启动时指定了会话号、还没说话：认得，文件还没有
  const named = { ...run, argv: ["pi", "--session-id", "mine"] };
  assert.deepEqual(sessions.locate(named), { file: "", id: "mine", sure: true });
  const mine = write(dir, "mine", cwd, started + 1000, []);
  assert.deepEqual(sessions.locate(named), { file: mine, id: "mine", sure: true });
  // 没指定的：进程起来以后建的那个
  assert.deepEqual(sessions.locate(run), { file: mine, id: "mine", sure: true });
  // 在程序里新开了对话：说第一句话之前没有文件，之后是新的那个
  const fresh = { ...named, fresh: started + 30000 };
  assert.equal(sessions.locate(fresh), null);
  const next = write(dir, "next", cwd, started + 31000, []);
  assert.deepEqual(sessions.locate(fresh), { file: next, id: "next", sure: true });
});

test("在同一个终端里退出再启动：上一次的关闭晚到，不动新的", async () => {
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const env = { PI_CODING_AGENT_DIR: scratch() };
  const dir = sessions.sessionDir(cwd, [], env);
  fs.mkdirSync(dir, { recursive: true });
  write(dir, "one", cwd, Date.UTC(2026, 0, 1), [user("u1", null, "第一次", 1)]);
  write(dir, "two", cwd, Date.UTC(2026, 0, 2), [user("u1", null, "第二次", 1)]);
  const at = (run) => ({ session: "t1", run, bind: 1, serve: 1 });
  const open = (run, id) => requests["session.open"]({ at: at(run), group: "session", ctx: { cwd, env }, argv: ["pi", "--session-id", id] });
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
  const made = plan({ ctx: { argv: [] }, options: { model: "acme/big", effort: "low", mode: "plan" } }, false);
  assert.deepEqual(made.argv.slice(0, 2), ["pi", "--session-id"]);
  assert.equal(made.conversation, made.argv[2]);
  assert.deepEqual(made.argv.slice(3), ["--model", "acme/big", "--thinking", "low"]);
  assert.deepEqual(made.with_prompt.argv.slice(-2), ["--", "{prompt}"]);
  assert.deepEqual(made.refused.map((one) => one.option), ["mode"]);

  const dir = scratch();
  const file = write(dir, "s9", "/work/demo", Date.UTC(2026, 0, 1), []);
  const back = plan({ ctx: { argv: ["pi", "--no-mcp"] }, ref: { conversation: "s9", records: { file } } }, true);
  assert.deepEqual(back.argv, ["pi", "--no-mcp", "--session", file]);
  assert.equal(back.conversation, "s9");
});

test("预设用了另一套配置：没在跑的对话照那一套找", async () => {
  const home = scratch();
  const cwd = process.platform === "win32" ? "C:\\work\\demo" : "/work/demo";
  const env = { PI_CODING_AGENT_DIR: home };
  const dir = sessions.sessionDir(cwd, [], env);
  fs.mkdirSync(dir, { recursive: true });
  const file = write(dir, "s9", cwd, Date.UTC(2026, 0, 1), [user("u1", null, "在另一套里", 1)]);
  const { origin } = requests["config.resolve"]({ ctx: { cwd, env } });
  assert.deepEqual(origin, { config_dir: home, cwd });
  const ref = { conversation: "s9", origin };
  assert.equal(requests["handoff.path"]({ ref }).path, file);
  assert.equal((await requests["records.read"]({ ref, mode: "open" })).items[0].text, "在另一套里");
  assert.deepEqual(plan({ ctx: { argv: [], cwd }, ref }, true).argv, ["pi", "--session", file]);

  // 会话另放在别处的预设：在哪也记进引用
  const flat = scratch();
  const other = write(flat, "s8", cwd, Date.UTC(2026, 0, 1), [user("u1", null, "另放的", 1)]);
  const made = requests["config.resolve"]({ ctx: { cwd, env, argv: ["pi", "--session-dir", flat] } });
  assert.deepEqual(made.records, { dir: flat });
  assert.equal(requests["handoff.path"]({ ref: { conversation: "s8", ...made } }).path, other);
  assert.throws(() => requests["handoff.path"]({ ref: { conversation: "s9", ...made } }), { code: codes.MISSING });
  const { sessions: listed } = await requests["sessions.list"]({ ctx: { cwd, env, argv: ["pi", "--session-dir", flat], program: "pi-agent/pi" } });
  assert.deepEqual(listed.map((one) => [one.ref.conversation, one.title]), [["s8", "另放的"]]);
});

test("在存着的全部对话里找字：几套配置存在同一处的只看一遍", async () => {
  const home = scratch();
  const env = { PI_CODING_AGENT_DIR: home };
  const dir = path.join(home, "sessions", "--work-demo--");
  fs.mkdirSync(dir, { recursive: true });
  const text = (text) => [{ type: "text", text }];
  const one = write(dir, "s1", "/work/demo", Date.UTC(2026, 0, 1), [user("u1", null, "修登录\n失败要重试", 1), assistant("a1", "u1", text("加了 Retry，重试 2 次"), "stop", 2)]);
  const flat = path.join(home, "flat");
  fs.mkdirSync(flat);
  // 另放在别处的那一套；只有工具里有的不算
  const tool = { type: "message", id: "r1", parentId: "u1", timestamp: at(2), message: { role: "toolResult", toolCallId: "c1", content: text("重试") } };
  write(flat, "s2", "/work/demo", Date.UTC(2026, 0, 2), [user("u1", null, "看看", 1), tool]);
  const ctxs = [{ env, program: "pi" }, { env, argv: ["pi", "--session-dir", flat], program: "pi" }];
  const find = (query) => requests["sessions.search"]({ ctxs, query, limit: 10, ms: 60000 });
  const { sessions: found, until } = await find("重试");
  assert.equal(until, undefined);
  assert.equal(found.length, 1);
  assert.equal(found[0].title, "修登录");
  assert.deepEqual(found[0].ref, { program: "pi", conversation: "s1", origin: { config_dir: home, cwd: "/work/demo" }, records: { file: one, dir } });
  assert.deepEqual(found[0].hits.map(({ item, role }) => [item, role]), [["u1", "user"], [found[0].hits[1].item, "assistant"]]);
  assert.equal((await find("RETRY")).sessions[0].hits.length, 1);
  assert.deepEqual((await find("看看")).sessions.map(({ ref }) => ref.conversation), ["s2"]);
});

test("在程序里换到别的对话（/resume）：照屏幕上重画的那几句认是哪个", () => {
  const sample = JSON.parse(fs.readFileSync(path.join(__dirname, "samples/1.2.0/idle-resumed.json"), "utf8"));
  const mark = marker(sample.screen);
  assert.equal(mark.kind, "resumed");
  assert.ok(mark.above.includes(" reply with the single word: beta"));
  // 新开对话的记号
  const fresh = JSON.parse(fs.readFileSync(path.join(__dirname, "samples/1.2.0/idle-new-session.json"), "utf8"));
  assert.equal(marker(fresh.screen).kind, "fresh");

  const dir = scratch();
  const one = write(dir, "one", "/work/demo", Date.UTC(2026, 0, 1), [user("u1", null, "reply with the single word: alpha", 1)]);
  const two = write(dir, "two", "/work/demo", Date.UTC(2026, 0, 2), [user("u1", null, "先说一句", 1), user("u2", "u1", "reply with the single word: beta", 2)]);
  assert.deepEqual(said(two, 3), ["先说一句", "reply with the single word: beta"]);
  const all = sessions.list(dir, "/work/demo");
  assert.equal(sessions.shown(all, mark.above, (file) => said(file, 3)).file, two);
  // 屏幕上没有哪个对话的话、两个对话最后一句一样：认不出
  assert.equal(sessions.shown(all, [" 别的"], (file) => said(file, 3)), null);
  assert.equal(sessions.shown(all, [" same"], () => ["same"]), null);

  // 认出来的照它；认不出的等它被写
  const run = { cwd: "/work/demo", argv: ["pi", "--session-dir", dir], env: {}, started: Date.UTC(2026, 0, 3), fresh: 0, switched: Date.now() + 60000, guess: two };
  assert.deepEqual(sessions.locate(run), { file: two, id: "two", sure: false });
  const blind = { ...run, guess: "" };
  assert.equal(sessions.locate(blind), null);
  fs.utimesSync(one, new Date(blind.switched + 1000), new Date(blind.switched + 1000));
  assert.deepEqual(sessions.locate(blind), { file: one, id: "one", sure: true });
  // 认过一次就定下来，别的对话后来被写了也不换
  fs.utimesSync(two, new Date(blind.switched + 2000), new Date(blind.switched + 2000));
  assert.equal(sessions.locate(blind).file, one);
});

test("在运行环境里起：指定会话号，带上配置目录；命令里写着接哪个对话的不再指定", () => {
  const dir = path.join(scratch(), "own");
  const ask = { ctx: { cwd: "/work/demo", env: { PI_CODING_AGENT_DIR: dir } }, runner: { key: "k1", cwd: "/work/demo" } };
  const fresh = plan({ ...ask, conversation: "c1" }, false);
  assert.deepEqual([fresh.argv, fresh.conversation], [["pi", "--session-id", "c1"], "c1"]);
  assert.deepEqual(fresh.mounts, [{ path: dir, mode: "rw", kind: "config" }]);
  assert.ok(fs.existsSync(dir));
  const again = plan({ ...ask, ctx: { ...ask.ctx, argv: ["pi", "--continue"] } }, false);
  assert.deepEqual([again.argv, again.conversation], [["pi", "--continue"], undefined]);
  assert.equal(plan({ ctx: ask.ctx }, false).mounts, undefined);
});
