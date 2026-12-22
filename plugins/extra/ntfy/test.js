// node --test plugins/extra/ntfy/test.js
"use strict";

const assert = require("node:assert/strict");
const http = require("node:http");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { send } = require("./main.js");

const NOTICE = { seq: 1, kind: "ask", at: 0, host: "dev", title: "修登录：等待确认", text: "运行 npm test" };
const going = { signal: new AbortController().signal };

/** 起一个假服务器，`answer(request, body, reply)` 是它怎么回。 */
async function server(t, answer) {
  const it = http.createServer((request, reply) => {
    let body = "";
    request.on("data", (some) => (body += some)).on("end", () => answer(request, body, reply));
  });
  await new Promise((resolve) => it.listen(0, "127.0.0.1", resolve));
  t.after(() => (it.closeAllConnections(), it.close()));
  return `127.0.0.1:${it.address().port}`;
}

const accepted = (reply, topic) => reply.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify({ id: "x", event: "message", topic }));

/** 发一条，回报的错；没报错是 null。 */
const failed = (values, notice = NOTICE, how = going) => send({ values: { topic: "kuai", ...values }, notice }, how).then(() => null, (err) => err);

test("发出去的样子：根路径、轻重、令牌去掉空白、没有第二行的", async (t) => {
  const got = [];
  const host = await server(t, (request, body, reply) => {
    got.push([request.method, request.url, request.headers.authorization, JSON.parse(body)]);
    accepted(reply, "kuai");
  });
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello();
  const values = { topic: " kuai ", server: ` http://${host}/别的路径 `, token: " tk_abc\n" };
  assert.deepEqual((await one.call("notify.send", { channel: "ntfy", values, notice: NOTICE })).result, {});
  const plain = { ...NOTICE, kind: "done", host: undefined, text: undefined };
  assert.deepEqual((await one.call("notify.send", { channel: "ntfy", values: { topic: "kuai", server: `http://${host}` }, notice: plain })).result, {});
  assert.equal(await one.end(), 0);
  assert.deepEqual(got, [
    ["POST", "/", "Bearer tk_abc", { topic: "kuai", title: "[dev] 修登录：等待确认", message: "运行 npm test", priority: 4 }],
    ["POST", "/", undefined, { topic: "kuai", title: "修登录：等待确认", message: "修登录：等待确认", priority: 3 }],
  ]);
});

test("会跳转的不跟：别的地址说出是哪，登录页说不是 ntfy", async (t) => {
  let to = "https://ntfy.example.com/";
  let asked = 0;
  const host = await server(t, (request, _, reply) => {
    asked += 1;
    if (request.method === "GET") return reply.end("<html>");
    reply.writeHead(302, { Location: to }).end();
  });
  const moved = await failed({ server: `http://${host}` });
  assert.equal(moved.message, "服务器跳转到 https://ntfy.example.com，请填写 ntfy 的实际地址");
  assert.equal(moved.en, "The server redirects to https://ntfy.example.com. Enter the actual address of ntfy");
  to = "/login";
  assert.equal((await failed({ server: `http://${host}` })).message, `${host} 不是 ntfy 服务器`);
  assert.equal(asked, 2);
});

test("回了 200 也要是 ntfy 回的", async (t) => {
  let body = "<html>请登录</html>";
  const host = await server(t, (_, __, reply) => reply.end(body));
  for (const one of ["<html>请登录</html>", "null", '"好"', "{}", ""]) {
    body = one;
    assert.equal((await failed({ server: `http://${host}` })).message, `${host} 不是 ntfy 服务器`, one);
  }
});

test("拒收的带上原因", async (t) => {
  let body = '{"code":40301,"http":403,"error":"forbidden"}';
  const host = await server(t, (_, __, reply) => reply.writeHead(403).end(body));
  assert.equal((await failed({ server: `http://${host}` })).message, `${host} 拒收：HTTP 403 forbidden`);
  body = "<html>";
  assert.equal((await failed({ server: `http://${host}` })).message, `${host} 拒收：HTTP 403`);
});

test("填错的说清楚，报错里没有令牌、密码", async () => {
  const cases = [
    [{ server: "ntfy.sh" }, /^服务器地址无效/],
    [{ server: "ftp://ntfy.sh" }, /^服务器地址无效/],
    [{ server: "http://me:hunter2@ntfy.sh" }, /不能带账号和密码/],
    [{ server: "https://ntfy.sh", token: "tk_abc\ntk_def" }, /^访问令牌无效/],
    [{ server: "https://ntfy.sh", token: "口令" }, /^访问令牌无效/],
  ];
  for (const [values, says] of cases) {
    const err = await failed(values);
    assert.match(err.message, says);
    assert.equal(err.code, -32602);
    assert.doesNotMatch(`${err.message}${err.en}`, /hunter2|tk_|口令/);
  }
});

test("连不上、不回答、kuaid 不等了", async (t) => {
  const err = await failed({ server: "http://127.0.0.1:1" });
  assert.match(err.message, /^无法连接 127\.0\.0\.1:1（.+）$/);
  const host = await server(t, (_, __, reply) => reply.write("{"));
  const slow = await failed({ server: `http://${host}` }, NOTICE, { ...going, wait: 200 });
  assert.deepEqual([slow.message, slow.en, slow.code], [`${host} 没有响应`, `No response from ${host}`, -32003]);
  const stop = new AbortController();
  setTimeout(() => stop.abort(), 100);
  assert.ok(await failed({ server: `http://${host}` }, NOTICE, { signal: stop.signal }));
});
