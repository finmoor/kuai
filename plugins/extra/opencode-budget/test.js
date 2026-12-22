// node --test plugins/extra/opencode-budget/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { stamp } = require("./main.js");

/** 一个假的 OpenCode 服务，和它写着地址的主目录；`answer(reply)` 是它怎么回。 */
async function world(t, answer) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-budget-"));
  const state = path.join(home, "state");
  const asked = [];
  const server = http.createServer((request, reply) => {
    asked.push([request.url, request.headers.authorization]);
    answer(reply);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const say = (host = "127.0.0.1") => {
    fs.mkdirSync(path.join(state, "opencode"), { recursive: true });
    fs.writeFileSync(path.join(state, "opencode", "service.json"), JSON.stringify({ url: `http://${host}:${server.address().port}`, password: "p" }));
  };
  const one = stand([path.join(__dirname, "main.js")], { env: { XDG_STATE_HOME: state, KUAI_PLUGIN_DATA: path.join(home, "data") } });
  await one.hello({ budget: 50 });
  t.after(async () => {
    await one.end();
    server.closeAllConnections();
    server.close();
  });
  return { one, say, asked, server, read: () => one.call("quota", { ctx: { home } }) };
}

test("花了多少、占预算几成；服务停了给上次的，写明时间", async (t) => {
  const now = new Date();
  const { one, say, asked, server, read } = await world(t, (reply) => reply.end(JSON.stringify({ data: { cost: 12.341 } })));
  assert.equal((await read()).error.message, "OpenCode 的后台服务未在运行");
  say("localhost");
  const { result } = await read();
  assert.equal(result.plan, "$12.34 / $50");
  const [window] = result.windows;
  assert.deepEqual([window.span, window.used], ["30d", 25]);
  assert.equal(new Date(window.resets * 1000).getDate(), 1);
  assert.ok(window.resets * 1000 > now.getTime() && window.minutes >= 28 * 1440);
  const [[url, auth]] = asked;
  const from = new Date(now.getFullYear(), now.getMonth(), 1).getTime();
  assert.equal(url, `/api/experimental/session/stats?from=${from}&tools=none`);
  assert.equal(auth, `Basic ${Buffer.from("opencode:p").toString("base64")}`);

  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  const kept = (await read()).result;
  assert.match(kept.plan, /^\$12\.34 \/ \$50 · (\d\d-\d\d )?\d\d:\d\d$/);
  assert.equal(kept.windows[0].used, 25);
  assert.equal(one.errors(), "");
});

test("旧版没有这个接口的、回答不对的：说清楚", async (t) => {
  let answer = (reply) => reply.writeHead(404).end("Not Found");
  const { say, read } = await world(t, (reply) => answer(reply));
  say();
  const why = async () => (await read()).error.message;
  const old = "此版本的 OpenCode 不提供花费统计，请更新";
  assert.equal(await why(), old);
  answer = (reply) => reply.end("<html>");
  assert.equal(await why(), old);
  answer = (reply) => reply.writeHead(500).end("<html>");
  assert.equal(await why(), "OpenCode 未返回花费（HTTP 500）");
  answer = (reply) => reply.end("null");
  assert.equal(await why(), "OpenCode 未返回花费（HTTP 200）");
});

test("地址不是本机的不连：密码不发到别处", async (t) => {
  const { say, read } = await world(t, () => assert.fail("不该来问"));
  say("192.0.2.1");
  assert.equal((await read()).error.message, "OpenCode 的后台服务未在运行");
});

test("时间：今天的只写几点", () => {
  const now = new Date(2026, 11, 23, 14, 3);
  assert.equal(stamp(new Date(2026, 11, 23, 9, 5).getTime(), now), "09:05");
  assert.equal(stamp(new Date(2026, 11, 2, 21, 30).getTime(), now), "12-02 21:30");
});
