// node --test plugins/extra/keepassxc/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { entries } = require("./main.js");

/** 替身的 keepassxc-cli：主密码在旁边的 word 里（没有是只用密钥文件），条目在 items.json 里；参数记进 args。 */
const CLI = `
const fs = require("node:fs");
const at = (name) => require("node:path").join(__dirname, name);
const args = process.argv.slice(2);
fs.appendFileSync(at("args"), JSON.stringify(args) + "\\n");
const typed = args.includes("--no-password") ? null : fs.readFileSync(0, "utf8").replace(/\\n$/, "");
const word = fs.existsSync(at("word")) ? fs.readFileSync(at("word"), "utf8") : null;
const quiet = args.includes("-q");
const no = (text) => { process.stderr.write(text + "\\n"); process.exit(1); };
if (!quiet && typed !== null) process.stderr.write("Enter password to unlock: \\n");
if (typed !== word) no(quiet ? "" : "Error while reading the database: Invalid credentials were provided, please try again.\\nIf this reoccurs, then your database file may be corrupt. (HMAC mismatch)");
const items = JSON.parse(fs.readFileSync(at("items.json"), "utf8"));
if (args[0] === "ls") process.stdout.write(items.map(([name]) => name + "\\n").join(""));
else {
  const found = items.find(([name]) => name === args.at(-1));
  if (!found) no("Could not find entry with path " + args.at(-1) + ".");
  process.stdout.write(found[1] + "\\n");
}
`;

/** 装好替身、起插件。`asked` 收着问了他什么，照先后用 `typed` 回答。 */
async function start(t, { word, settings = {}, typed = [], items = [["servers/web", " p@ss 密 "], ["servers/db", "two"]] }) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-keepassxc-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const put = (name, text) => fs.writeFileSync(path.join(dir, name), text);
  put("cli.js", CLI);
  put("items.json", JSON.stringify(items));
  put("a.kdbx", "");
  if (word !== undefined) put("word", word);
  if (process.platform === "win32") put("keepassxc-cli.cmd", `@"${process.execPath}" "%~dp0cli.js" %*\r\n`);
  else {
    put("keepassxc-cli", `#!/bin/sh\nexec "${process.execPath}" "$(dirname "$0")/cli.js" "$@"\n`);
    fs.chmodSync(path.join(dir, "keepassxc-cli"), 0o755);
  }
  const asked = [];
  const answers = {
    "host.ask": (what) => {
      asked.push(what);
      const next = typed.shift();
      if (next === undefined) throw Object.assign(new Error("已取消"), { code: -32007 });
      return { values: { password: next } };
    },
  };
  const one = stand([path.join(__dirname, "main.js")], { env: { PATH: `${dir}${path.delimiter}${process.env.PATH}` }, answers });
  await one.hello({ file: path.join(dir, "a.kdbx"), ...settings });
  const by = { lang: "zh-CN", client: "cli", ask: "k1" };
  return {
    dir,
    put,
    asked,
    end: one.end,
    get: (name, who = by) => one.call("secret.get", { secret: "db", name, by: who }),
    list: (query, who = by) => one.call("secret.list", { secret: "db", query, by: who }),
    args: () => fs.readFileSync(path.join(dir, "args"), "utf8").trim().split("\n").map((line) => JSON.parse(line)),
  };
}

const away = { lang: "zh-CN" };

test("存了主密码的：没人在场也取得到，前后的空格留着，主密码不进参数", async (t) => {
  const one = await start(t, { word: "主密码 1", settings: { password: "主密码 1" } });
  assert.deepEqual((await one.get("servers/web", away)).result, { value: " p@ss 密 " });
  assert.deepEqual(one.args(), [["show", "-a", "Password", "-q", "--", path.join(one.dir, "a.kdbx"), "servers/web"]]);
  const none = (await one.get("servers/nope", away)).error;
  assert.deepEqual([none.code, none.message, none.data.en], [-32012, "未找到条目 servers/nope", "Item servers/nope was not found"]);
  one.put("word", "换过了");
  assert.equal((await one.get("servers/web")).error.message, "无法打开数据库：主密码或密钥文件不正确");
  assert.equal(one.asked.length, 0);
  assert.equal(await one.end(), 0);
});

test("没存的问他，问到对为止，之后不再问；没人在场的要先解锁过", async (t) => {
  const one = await start(t, { word: "right", typed: ["wrong", "right", "new"] });
  const locked = (await one.get("servers/web", away)).error;
  assert.deepEqual([locked.code, locked.message], [-32011, "数据库未解锁"]);
  // 两个请求一起要：只问一次
  const both = await Promise.all([one.get("servers/web"), one.get("servers/db")]);
  assert.deepEqual(both.map((got) => got.result.value), [" p@ss 密 ", "two"]);
  assert.deepEqual(one.asked.map((what) => what.errors), [undefined, { password: "主密码或密钥文件不正确" }]);
  assert.deepEqual([one.asked[0].title, one.asked[0].text, one.asked[0].ask], ["解锁 KeePassXC", "a.kdbx", "k1"]);
  assert.equal((await one.get("servers/db", away)).result.value, "two");
  // 主密码改了：没人在场是锁着，有人就重新问
  one.put("word", "new");
  assert.equal((await one.get("servers/db", away)).error.code, -32011);
  assert.equal((await one.get("servers/db")).result.value, "two");
  assert.equal(one.asked.length, 3);
  assert.equal(await one.end(), 0);
});

test("他取消了", async (t) => {
  const one = await start(t, { word: "right" });
  const both = await Promise.all([one.get("servers/web"), one.get("servers/db")]);
  assert.deepEqual(both.map((got) => got.error.code), [-32007, -32007]);
  assert.equal(one.asked.length, 1);
});

test("只用密钥文件的不用问", async (t) => {
  const key = path.join(os.tmpdir(), `kuai-keepassxc-${process.pid}.keyx`);
  fs.writeFileSync(key, "");
  t.after(() => fs.rmSync(key));
  const one = await start(t, { settings: { key } });
  assert.equal((await one.get("servers/db", away)).result.value, "two");
  assert.ok(one.args().every((args) => args.includes("--no-password") && args[args.indexOf("--key-file") + 1] === key));
});

test("列出来的：分组、空的、回收站里的不算，照打的字筛", async (t) => {
  const said = ["top", "servers/", "servers/web 1", "servers/[prod]", "库/", "库/[empty]", "空/[空]", "a", "a", "Recycle Bin/old", ""].join("\n");
  assert.deepEqual([...entries(said)], [["top", 1], ["servers/web 1", 1], ["servers/[prod]", 1], ["a", 2]]);
  const one = await start(t, { word: "x", settings: { password: "x" }, items: [["top"], ["servers/web"], ["servers/db"], ["servers/db"]] });
  assert.deepEqual((await one.list("")).result.items, [
    { name: "top", label: "top", detail: "" },
    { name: "servers/web", label: "web", detail: "servers" },
    { name: "servers/db", label: "db", detail: "servers，有 2 条同名，取第一条" },
  ]);
  assert.deepEqual((await one.list("DB serv")).result.items.map((item) => item.name), ["servers/db"]);
  // 接着打字不再打开一遍
  assert.equal(one.args().length, 1);
});

test("没填、填错的说清楚", async (t) => {
  const says = async (settings) => (await (await start(t, { word: "x", settings: { password: "x", ...settings } })).get("a", away)).error;
  assert.equal((await says({ file: "" })).message, "请先在插件的设置中填写数据库");
  assert.equal((await says({ file: "a.kdbx" })).message, "请填写数据库的完整路径：a.kdbx");
  const lost = path.join(os.tmpdir(), "kuai-no-such.kdbx");
  assert.deepEqual([(await says({ file: lost })).code, (await says({ key: lost })).message], [-32012, `密钥文件不存在：${lost}`]);
  assert.equal((await says({ command: "kuai-no-such-cli" })).message, "未找到命令 kuai-no-such-cli");
});
