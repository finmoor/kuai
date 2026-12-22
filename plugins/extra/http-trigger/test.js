// node --test plugins/extra/http-trigger/test.js
"use strict";

const assert = require("node:assert/strict");
const net = require("node:net");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");

const TOKEN = "口令 k7Q2";

/** 一个没人用的端口。 */
const free = () =>
  new Promise((resolve) => {
    const server = net.createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

const start = async (settings) => {
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello({ token: TOKEN, port: await free(), ...settings });
  return one;
};

/** 发一个请求，回状态码；连不上回错误码。照字节写：Node 自己的客户端会把请求头里的字再编一遍。 */
const ask = (port, at, { token = TOKEN, method = "POST" } = {}) =>
  new Promise((resolve) => {
    let got = "";
    const client = net.connect(port, "127.0.0.1", () => {
      const auth = token === null ? "" : `Authorization: Bearer ${token}\r\n`;
      client.write(`${method} ${at} HTTP/1.1\r\nHost: localhost\r\n${auth}Content-Length: 2\r\nConnection: close\r\n\r\n{}`);
    });
    client.on("data", (some) => (got += some)).on("end", () => resolve(Number(got.split(" ")[1])));
    client.on("error", (err) => resolve(err.code));
  });

const isFired = (message) => message.method === "trigger.fired";

test("带对口令、路径对得上才报；怪的路径不让它退出", async () => {
  const port = await free();
  const one = await start({ port });
  const watch = (key, at) => one.call("trigger.watch", { key, trigger: "http", params: { path: at } });
  assert.deepEqual((await watch("k1", "/部署//web/")).result, {});
  assert.deepEqual((await watch("k2", "")).result, {});

  assert.equal(await ask(port, "/x", { token: null }), 401);
  assert.equal(await ask(port, "/x", { token: "k7Q2" }), 401);
  assert.equal(await ask(port, "/x"), 404);
  assert.equal(await ask(port, "/%E0%A4%A"), 400);

  const web = encodeURI("//部署/web");
  assert.equal(await ask(port, `${web}?a=1`), 202);
  assert.deepEqual((await one.next(isFired)).params, { key: "k1", summary: "POST /部署/web" });
  // 只有斜杠的：就是空路径
  assert.equal(await ask(port, "//", { method: "GET" }), 202);
  assert.deepEqual((await one.next(isFired)).params, { key: "k2", summary: "GET /" });
  // 经代理来的写着整个网址
  assert.equal(await ask(port, `http://127.0.0.1:${port}/none`), 404);

  // 都撤了：端口放开
  await one.call("trigger.unwatch", { key: "k1" });
  assert.equal(await ask(port, web), 404);
  await one.call("trigger.unwatch", { key: "k2" });
  assert.equal(await ask(port, "/"), "ECONNREFUSED");
  assert.deepEqual((await watch("k1", "a")).result, {});
  assert.equal(await ask(port, "/a"), 202);
  assert.equal(await one.end(), 0);
});

test("连着来的并成一次，隔满了再报", { timeout: 20_000 }, async () => {
  const port = await free();
  const one = await start({ port });
  await one.call("trigger.watch", { key: "k1", trigger: "http", params: { path: "a" } });
  const since = Date.now();
  for (let at = 0; at < 4; at += 1) assert.equal(await ask(port, "/a"), 202);
  await one.next(isFired);
  assert.ok(Date.now() - since < 2000);
  await one.next(isFired);
  const took = Date.now() - since;
  assert.ok(took >= 5400 && took < 9000, `${took}`);
  let more = false;
  void one.next(isFired).then(() => (more = true));
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(more, false);
  assert.equal(await one.end(), 0);
});

test("端口不对、被占用、没填口令：说清楚", async () => {
  const watch = async (settings) => {
    const one = await start(settings);
    const { error } = await one.call("trigger.watch", { key: "k1", trigger: "http", params: { path: "a" } });
    await one.end();
    return error.message;
  };
  for (const port of [0, -1, 70000, 8795.5, undefined]) assert.equal(await watch({ port }), "插件设置中的端口应为 1～65535 的整数");
  assert.equal(await watch({ token: "" }), "请先在插件的设置中填写口令");
  const taken = net.createServer().listen(0, "127.0.0.1");
  await new Promise((resolve) => taken.on("listening", resolve));
  const { port } = taken.address();
  assert.equal(await watch({ port }), `端口 ${port} 已被占用`);
  taken.close();
});
