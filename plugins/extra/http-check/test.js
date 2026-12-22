// node --test plugins/extra/http-check/test.js
"use strict";

const assert = require("node:assert/strict");
const http = require("node:http");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { check } = require("./check.js");

test("运行什么：网址不写在参数里，写错的说得出", async () => {
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello();
  const plan = (url) => one.call("job.plan", { job: "http", values: { url, status: 200, limit: 10 }, cwd: "/", task: { id: "a", name: "首页" }, by: { lang: "en" } });
  const { result } = await plan("https://example.com/?key=k1");
  assert.deepEqual(result.argv, [process.execPath, path.join(__dirname, "check.js")]);
  assert.deepEqual(JSON.parse(result.env.HTTP_CHECK), { url: "https://example.com/?key=k1", status: 200, limit: 10, lang: "en" });
  for (const wrong of ["example.com", "ftp://example.com/", ""]) assert.match((await plan(wrong)).error.message, /网址应以/);
  await one.end();
});

test("核对：状态码、文字、跳转、没响应、连不上", async (t) => {
  const server = http.createServer((ask, reply) => {
    if (ask.url === "/slow") return;
    if (ask.url === "/moved") return void reply.writeHead(302, { location: "/ok" }).end();
    if (ask.url === "/bad") return void reply.writeHead(500).end("\u001b[2J坏了\n第二行");
    reply.end("状态：正常");
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => (server.closeAllConnections(), server.close()));
  const at = `http://127.0.0.1:${server.address().port}`;
  const last = async (ask) => {
    const { ok, lines } = await check(ask);
    return [ok, lines.at(-1)];
  };

  const good = await check({ url: `${at}/ok`, has: "正常" });
  assert.ok(good.ok && /^200 · \d+ 毫秒 · 15 字节$/.test(good.lines.at(-1)), good.lines.join("\n"));
  assert.equal((await last({ url: `${at}/moved` }))[0], true);
  assert.equal((await last({ url: `${at}/moved`, status: 302 }))[0], true);
  const bad = await check({ url: `${at}/bad` });
  assert.deepEqual(bad.lines.slice(2), ["[2J坏了", "第二行", "状态码为 500，应为 200"]);
  assert.deepEqual(await last({ url: `${at}/ok`, has: "成功" }), [false, "响应中没有「成功」"]);
  assert.deepEqual(await last({ url: `${at}/slow`, limit: 0.2, lang: "en" }), [false, "No response within 0.2 seconds"]);
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  assert.deepEqual(await last({ url: `${at}/ok` }), [false, "无法访问：ECONNREFUSED"]);
});
