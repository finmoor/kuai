// node --test plugins/extra/session-stats/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { run } = require("./kuai.js");
const { byFolder, numstat, untracked } = require("./stats.js");

test("读 numstat：改名、二进制、带空格和制表符的名字", () => {
  assert.deepEqual(numstat("3\t1\tsrc/a b.js\x000\t0\t\0old/x.js\0new/x.js\0-\t-\tlogo.png\x005\t0\ta\tb\0"), [
    { path: "src/a b.js", add: 3, del: 1 },
    { path: "new/x.js", add: 0, del: 0 },
    { path: "logo.png", add: 0, del: 0 },
    { path: "a\tb", add: 5, del: 0 },
  ]);
  assert.deepEqual(numstat(""), []);
});

test("没加进 git 的数行：末尾没换行的也算，二进制的不算", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-stats-"));
  for (const [name, text] of [["a", "1\n2"], ["b", "1\n2\n"], ["c", ""], ["d", "1\0\n"]]) fs.writeFileSync(path.join(root, name), text);
  const files = await untracked(root, ["a", "b", "c", "d", "none"]);
  assert.deepEqual(files.map((one) => one.add), [2, 2, 0, 0, 0]);
  fs.rmSync(root, { recursive: true });
});

test("按目录加起来：两层，多的合成一行", () => {
  const few = byFolder([
    { path: "README.md", add: 1, del: 0 },
    { path: "src/web/a/b.js", add: 5, del: 5 },
    { path: "src/web/c.js", add: 1, del: 0 },
  ]);
  assert.deepEqual(few, {
    shown: [
      { name: "src/web", files: 2, add: 6, del: 5 },
      { name: "/", files: 1, add: 1, del: 0 },
    ],
    rest: null,
  });
  const many = byFolder(Array.from({ length: 12 }, (_, n) => ({ path: `d${n}/x`, add: 100 - n, del: 1 })));
  assert.equal(many.shown.length, 9);
  assert.deepEqual(many.rest, { folders: 3, add: 91 + 90 + 89, del: 3 });
});

test("打开着：没有改动、有了改动、不是仓库", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-stats-"));
  const by = { lang: "zh-CN" };
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello();
  const open = async (key) => (await one.call("view.open", { key, panel: "stats", target: { kind: "session", path: root }, by })).result.blocks;
  // 上层目录可能就是仓库：建一个空的 .git 文件挡住
  fs.writeFileSync(path.join(root, ".git"), "");
  assert.equal((await open("1"))[0].text, "不在 Git 仓库中");
  fs.rmSync(path.join(root, ".git"));
  await run("git", ["init", "--quiet", root]);
  assert.equal((await open("2"))[0].text, "暂无改动");
  fs.mkdirSync(path.join(root, "src"));
  fs.writeFileSync(path.join(root, "src", "a.js"), "1\n2\n");
  // 自己隔几秒看一次，变了就说
  const changed = await one.next((message) => message.method === "view.changed" && message.params.key === "2");
  const [pairs, table] = changed.params.blocks;
  assert.deepEqual(pairs.pairs, [["改动", "1 个文件 · +2 −0"], ["未提交", "1 个文件"]]);
  assert.deepEqual(table.rows, [{ cells: ["src", 2, 0] }]);
  assert.equal(await one.end(), 0);
  fs.rmSync(root, { recursive: true });
});
