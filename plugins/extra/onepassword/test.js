// node --test plugins/extra/onepassword/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { items, said } = require("./main.js");

const WORK = { id: "v1", name: "Work" };
const HOME = { id: "v2", name: "家里" };
const ITEMS = [
  { id: "i1", title: "Web 1", vault: WORK, category: "LOGIN", additional_information: "ops" },
  { id: "i2", title: "db", vault: WORK, category: "DATABASE", additional_information: "—" },
  { id: "i3", title: "DB", vault: WORK, category: "SERVER" },
  { id: "i4", title: "路由器", vault: HOME, category: "PASSWORD" },
  { id: "i5", title: "token", vault: HOME, category: "API_CREDENTIAL" },
  { id: "i6", title: "note", vault: HOME, category: "SECURE_NOTE" },
];

/** 替身的 op：signed 在就是登录着（他在应用里点了确认），令牌只认 ops_ok；参数记进 args。 */
const OP = `
const fs = require("node:fs");
const at = (name) => require("node:path").join(__dirname, name);
const args = process.argv.slice(2);
fs.appendFileSync(at("args"), JSON.stringify(args) + "\\n");
const no = (text) => { process.stderr.write(text + "\\n"); process.exit(1); };
const say = (text) => no("[ERROR] 2026/01/02 03:04:05 " + text);
const token = process.env.OP_SERVICE_ACCOUNT_TOKEN;
if (fs.existsSync(at("none")) && !token) no("No accounts configured for use with 1Password CLI.\\n\\n - Turn on…\\n[ERROR] 2026/01/02 03:04:05 could not read secret: error initializing client: ");
if (token ? token !== "ops_ok" : !fs.existsSync(at("signed"))) say("account is not signed in");
if (args[0] === "item") process.stdout.write(fs.readFileSync(at("items.json"), "utf8"));
if (args[0] === "read") {
  if (args[2] !== "op://Work/Web 1/password") say("could not read secret '" + args[2] + "': \\"x\\" isn't an item");
  process.stdout.write(" p@ss 密\\n");
}
`;

/** 装好替身、起插件。 */
async function start(t, settings = {}, signed = "signed") {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-onepassword-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const put = (name, text) => fs.writeFileSync(path.join(dir, name), text);
  put("op.js", OP);
  put("items.json", JSON.stringify(ITEMS));
  put(signed, "");
  if (process.platform === "win32") put("op.cmd", `@"${process.execPath}" "%~dp0op.js" %*\r\n`);
  else {
    put("op", `#!/bin/sh\nexec "${process.execPath}" "$(dirname "$0")/op.js" "$@"\n`);
    fs.chmodSync(path.join(dir, "op"), 0o755);
  }
  const env = { PATH: `${dir}${path.delimiter}${process.env.PATH}`, OP_SERVICE_ACCOUNT_TOKEN: "" };
  const one = stand([path.join(__dirname, "main.js")], { env });
  await one.hello(settings);
  const by = { lang: "zh-CN", client: "cli", ask: "k1" };
  return {
    end: one.end,
    left: one.left,
    get: (name, who = by) => one.call("secret.get", { secret: "op", name, by: who }),
    list: (query, who = by) => one.call("secret.list", { secret: "op", query, by: who }),
    args: () => fs.readFileSync(path.join(dir, "args"), "utf8").trim().split("\n").map((line) => JSON.parse(line)),
  };
}

const away = { lang: "zh-CN" };
const WEB = "op://Work/Web 1/password";

test("有人在场的直接取，说一声在等什么；末尾的换行是密码里的，留着", async (t) => {
  const one = await start(t, { account: "my.1password.com" });
  assert.deepEqual((await one.get(WEB)).result, { value: " p@ss 密\n" });
  assert.deepEqual(one.args(), [["read", "--no-newline", WEB, "--account", "my.1password.com"]]);
  assert.deepEqual(one.left("host.progress").map(({ params }) => params), [{ ask: "k1", text: "正在等待 1Password" }]);
  const none = (await one.get("op://Work/x/password")).error;
  assert.equal(none.message, `could not read secret 'op://Work/x/password': "x" isn't an item`);
  assert.equal((await one.get("Web 1")).error.message, "条目应写成 op://保管库/条目/字段：Web 1");
  assert.equal(await one.end(), 0);
});

test("没人在场的先看登录着没有，不惊动应用", async (t) => {
  const open = await start(t);
  assert.equal((await open.get(WEB, away)).result.value, " p@ss 密\n");
  assert.deepEqual(open.args().map(([what]) => what), ["whoami", "read"]);
  const shut = await start(t, {}, "locked");
  const err = (await shut.get(WEB, away)).error;
  assert.deepEqual([err.code, err.message, err.data.en], [-32011, "1Password 未解锁", "1Password is locked"]);
  assert.deepEqual(shut.args().map(([what]) => what), ["whoami"]);
  const none = await start(t, {}, "none");
  for (const who of [away, undefined]) {
    const { code, message } = (await none.get(WEB, who)).error;
    assert.equal(code, -32004);
    assert.match(message, /^op 未登录账号。/);
  }
});

test("填了服务账号令牌的：没人在场也取得到，令牌不进参数", async (t) => {
  const one = await start(t, { token: " ops_ok\n", account: "my.1password.com" }, "locked");
  assert.equal((await one.get(WEB, away)).result.value, " p@ss 密\n");
  assert.deepEqual(one.args(), [["read", "--no-newline", WEB]]);
});

test("列出来的写成引用：写不进引用的、重名的用 ID，没有密码的不列", async (t) => {
  assert.deepEqual(items(JSON.stringify(ITEMS)), [
    { name: WEB, label: "Web 1", detail: "ops · Work" },
    { name: "op://Work/i2/password", label: "db", detail: "Work" },
    { name: "op://Work/i3/password", label: "DB", detail: "Work" },
    { name: "op://v2/i4/password", label: "路由器", detail: "家里" },
    { name: "op://v2/token/credential", label: "token", detail: "家里" },
  ]);
  const one = await start(t);
  assert.equal((await one.list("")).result.items.length, 5);
  assert.deepEqual((await one.list("家里 TOK")).result.items.map((item) => item.label), ["token"]);
  // 接着打字不再问一遍
  assert.equal(one.args().length, 1);
  assert.equal(said("[ERROR] 2026/01/02 03:04:05 no such vault: \n"), "no such vault");
});
