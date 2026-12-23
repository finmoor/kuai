// node --test plugins/extra/todo/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { KEEP, List, repoOf, when } = require("./list.js");

test("增删、过期、按仓库数", () => {
  const list = new List([null, { id: "old", text: "旧", repo: "/a/web", done: 1000 }]);
  assert.equal(list.items.length, 1);
  assert.ok(list.add({ text: " 写\n文档 ", repo: "/a/web" }, 5));
  assert.ok(!list.add({ text: " \n " }, 5));
  list.add({ text: "x", repo: "/b/web" }, 6);
  list.add({ text: "y" }, 7);
  assert.deepEqual(list.items.map((one) => one.text), ["y", "x", "写 文档", "旧"]);
  assert.deepEqual(list.repos(), [
    { repo: "/a/web", left: 1, name: "a/web" },
    { repo: "/b/web", left: 1, name: "b/web" },
  ]);
  assert.equal(list.expire(1000 + KEEP), 0);
  assert.equal(list.expire(1001 + KEEP), 1);
  assert.equal(list.repos().length, 2);
});

test("目录在哪个仓库里：工作树算主仓库", () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-todo-")));
  const [repo, tree] = [path.join(root, "app"), path.join(root, "app-fix")];
  fs.mkdirSync(path.join(repo, ".git", "worktrees", "fix"), { recursive: true });
  fs.mkdirSync(path.join(repo, "src"));
  fs.mkdirSync(path.join(tree, "src"), { recursive: true });
  fs.writeFileSync(path.join(tree, ".git"), `gitdir: ${path.join(repo, ".git", "worktrees", "fix").replaceAll("\\", "/")}\n`);
  assert.equal(repoOf(path.join(repo, "src")), repo);
  assert.equal(repoOf(path.join(tree, "src")), repo);
  assert.equal(repoOf(root), "");
  fs.rmSync(root, { recursive: true });
});

test("时间的写法", () => {
  const at = (...parts) => new Date(...parts).getTime();
  const now = at(2026, 0, 2, 10, 0);
  assert.equal(when(at(2026, 0, 2, 0, 5), now), "00:05");
  assert.equal(when(at(2026, 0, 1, 23, 5), now), "昨天 23:05");
  assert.equal(when(at(2025, 11, 31, 23, 5), now), "2025-12-31");
  assert.equal(when(at(2026, 0, 1, 23, 5), at(2026, 5, 1), true), "01-01");
});

test("从消息、输入框加；快速打开里清空", async () => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-todo-"));
  const one = stand([path.join(__dirname, "main.js")], { env: { KUAI_PLUGIN_DATA: data } });
  await one.hello();
  const by = { lang: "zh-CN", ask: "1" };
  const run = (command, target) => one.call("command.run", { command, target, by });
  const inside = { session: "t1", name: "修登录", path: data };
  // 后面写了字的不用问
  const done = await run("note", { kind: "input", text: "买菜", ...inside });
  assert.deepEqual(done.result, { message: "已添加待办" });
  // 消息的字先填上，写成一行
  const asked = run("add", { kind: "message", item: "a", role: "assistant", text: "第一行\n第二行", ...inside });
  const ask = await one.next((message) => message.method === "host.ask");
  assert.deepEqual(ask.params.values, { text: "第一行 第二行" });
  one.send({ id: ask.id, result: { values: { text: "改过的" } } });
  assert.deepEqual((await asked).result, { message: "已添加待办" });
  const kept = () => JSON.parse(fs.readFileSync(path.join(data, "list.json"), "utf8"));
  assert.deepEqual(kept().map((one) => [one.text, one.from]), [
    ["改过的", { kind: "session", name: "修登录" }],
    ["买菜", { kind: "session", name: "修登录" }],
  ]);
  assert.deepEqual((await run("open", { kind: "app" })).result, { open: { page: "todo/todo" } });
  assert.deepEqual((await run("clear", { kind: "app" })).result, { message: "没有已完成的待办" });
  assert.equal(await one.end(), 0);
  fs.rmSync(data, { recursive: true });
});

test("两端开着：一端加了，另一端跟着变；存下来，重起还在", async () => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-todo-"));
  const start = async () => {
    const one = stand([path.join(__dirname, "main.js")], { env: { KUAI_PLUGIN_DATA: data } });
    await one.hello();
    return one;
  };
  const by = { lang: "en" };
  const one = await start();
  for (const key of ["1", "2"]) {
    const { result } = await one.call("view.open", { key, page: "todo", by });
    assert.ok(JSON.stringify(result.blocks).includes("No to-dos"));
  }
  const done = await one.call("view.action", { key: "1", action: "add", item: "", values: { text: "写文档" }, by });
  assert.equal(done.error, undefined);
  const other = await one.next((message) => message.method === "view.changed" && message.params.key === "2");
  assert.ok(JSON.stringify(other.params.blocks).includes("写文档"));
  const gone = await one.call("view.action", { key: "1", action: "done", item: "没有的", values: {}, by });
  assert.equal(gone.error.data?.en ?? gone.error.message, "This to-do has been deleted");
  assert.equal(await one.end(), 0);

  const again = await start();
  const { result } = await again.call("view.open", { key: "1", page: "todo", by });
  assert.ok(JSON.stringify(result.blocks).includes("写文档"));
  assert.equal(await again.end(), 0);
  fs.rmSync(data, { recursive: true });
});
