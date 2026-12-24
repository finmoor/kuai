// node --test plugins/extra/prompts/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { Prompts, blanks, fill, literal } = require("./prompts.js");

test("要填的几处", () => {
  const text = "用 {{ 语言 = 中文 }} 写 {{什么}}，{{语言}}，{{}} {{a\nb}}";
  assert.deepEqual(blanks(text), [
    { name: "语言", value: "中文" },
    { name: "什么", value: "" },
  ]);
  // 填的里面有 $& 也照原样
  assert.equal(fill(text, { 语言: "$&", 什么: "说明" }), "用 $& 写 说明，$&，{{}} {{a\nb}}");
  assert.deepEqual(blanks("没有要填的"), []);
  // 别的语法里的、写明原样的不算
  const odd = "run: ${{ secrets.TOKEN }} \\{{ name }} {{谁}}";
  assert.deepEqual(blanks(odd), [{ name: "谁", value: "" }]);
  assert.equal(fill(odd, { 谁: "\\{{我}}" }), "run: ${{ secrets.TOKEN }} {{ name }} \\{{我}}");
  const text2 = "<p>{{ user.name }}</p> \\{{a}} ${{ b }} {{c=1}}";
  assert.deepEqual(blanks(literal(text2)), []);
  assert.equal(fill(literal("<p>{{ user.name }}</p> ${{ b }} {{c=1}}"), {}), "<p>{{ user.name }}</p> ${{ b }} {{c=1}}");
});

test("按名称找：一样的只有它，不然是有它的；用得多的在前", () => {
  const all = new Prompts([null, { id: "1", name: "审查", text: "a", used: 0 }]);
  all.put({ name: " 审查安全 ", text: "b" });
  all.put({ name: "Commit", text: "c" });
  all.items[1].used = 3;
  const names = (found) => found.map((one) => one.name);
  assert.deepEqual(names(all.match("审查")), ["审查"]);
  assert.deepEqual(names(all.match("审")), ["审查安全", "审查"]);
  assert.deepEqual(names(all.match(" commit")), ["Commit"]);
  assert.deepEqual(names(all.match("没有")), []);
  assert.ok(all.taken("COMMIT") && !all.taken("commit", all.items[2].id));
  all.put({ id: "1", name: "看代码", text: "d" });
  assert.equal(all.items.length, 3);
  assert.equal(all.find("1").text, "d");
});

const by = { lang: "zh-CN", ask: "1" };

async function start() {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-prompts-"));
  const one = stand([path.join(__dirname, "main.js")], { env: { KUAI_PLUGIN_DATA: data } });
  await one.hello();
  const run = (command, target) => one.call("command.run", { command, target, by });
  /** 等它问，照 `values` 答；回它问的 */
  const answer = async (values) => {
    const { id, params } = await one.next((message) => message.method === "host.ask");
    one.send({ id, result: { values } });
    return params;
  };
  const kept = () => JSON.parse(fs.readFileSync(path.join(data, "prompts.json"), "utf8"));
  const end = async () => {
    assert.equal(await one.end(), 0);
    fs.rmSync(data, { recursive: true });
  };
  return { one, run, answer, kept, end };
}

test("页面里加，输入框里打名称插入；要填的先问", async () => {
  const { one, run, answer, kept, end } = await start();
  const typed = (text) => run("insert", { kind: "input", session: "t1", text });
  // 一个都没有：去页面
  assert.deepEqual((await typed("审查")).result, { open: { page: "prompts/prompts" }, message: "请先添加提示词" });

  await one.call("view.open", { key: "k", page: "prompts", by });
  const add = async (...tries) => {
    const done = one.call("view.action", { key: "k", action: "add", item: "", values: {}, by });
    const asked = [];
    for (const values of tries) asked.push(await answer(values));
    assert.equal((await done).error, undefined);
    return asked;
  };
  await add({ name: "审查", text: "审查改动\n只看 {{目录=src}}" });
  // 重名的写在那一格，填过的留着
  const [, again] = await add({ name: "审查", text: "b" }, { name: "审查安全", text: "b" });
  assert.deepEqual([again.errors, again.values], [{ name: "已有同名的提示词" }, { name: "审查", text: "b" }]);

  const done = typed("审查");
  const asked = await answer({ v0: "web" });
  assert.deepEqual([asked.title, asked.fields[0].label, asked.values], ["审查", "目录", { v0: "src" }]);
  assert.deepEqual((await done).result, { insert: { text: "审查改动\n只看 web" } });
  assert.deepEqual(kept().map((one) => one.used), [1, 0]);

  // 对得上几个的、从菜单里点的，问用哪个
  const menu = run("insert", { kind: "session", session: "t1" });
  const choice = await answer({ id: kept()[1].id });
  assert.deepEqual(choice.fields[0].option_names, ["审查", "审查安全"]);
  assert.deepEqual((await menu).result, { insert: { text: "b" } });
  await end();
});

test("消息存为提示词；太长的不存；删了的说一声", async () => {
  const { one, run, answer, kept, end } = await start();
  const message = { kind: "message", session: "t1", item: "a", role: "user", text: "第一行\n第二行" };
  const done = run("save", message);
  assert.deepEqual((await answer({ name: "两行", text: message.text })).values, { name: "", text: message.text });
  assert.deepEqual((await done).result, { message: "已存为提示词" });
  assert.equal(kept()[0].text, message.text);
  assert.equal((await run("save", { ...message, cut: true })).error.message, "此消息过长，无法存为提示词");

  await one.call("view.open", { key: "k", page: "prompts", by });
  const act = (action, item) => one.call("view.action", { key: "k", action, item, values: {}, by });
  const { id } = kept()[0];
  assert.deepEqual((await act("copy", id)).result, { copy: message.text });
  await act("drop", id);
  assert.deepEqual(kept(), []);
  assert.equal((await act("copy", id)).error.message, "此提示词已被删除");
  await end();
});
