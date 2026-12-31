// node --test plugins/sdk/test.js
"use strict";

const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const { Books, entries, peek, search } = require("./jsonl.js");
const { HELLO, stand } = require("./stand.js");

const SDK = path.join(__dirname, "kuai.js");
const JSONL = path.join(__dirname, "jsonl.js");

/** 起一个用 SDK 写的插件：`source` 是它的代码。 */
const plugin = (source, env) => stand(["-e", `const kuai = require(${JSON.stringify(SDK)});\n${source}`], { env });

test("握手、心跳、关了标准输入就退出", async () => {
  const one = plugin(`
    kuai.serve(
      { "command.run": () => ({ message: kuai.settings.word }) },
      { start: (init) => kuai.log("起来了", init.kuaid), lanes: { watch: 1 } },
    );
    setInterval(() => {}, 1000);`);
  const hello = await one.call("initialize", { ...HELLO, settings: { word: "好" } });
  assert.deepEqual(hello.result, { protocol: 4, methods: ["command.run"], lanes: { watch: 1 } });
  assert.equal((await one.call("command.run", {})).result.message, "好");
  one.send({ method: "ping", params: { n: 7 } });
  assert.deepEqual((await one.next((message) => message.method === "pong")).params, { n: 7 });
  one.child.stdin.end();
  assert.equal(await one.closed, 0);
  assert.match(one.errors(), /起来了 0\.0\.0/);
});

test("报错：给人看的带码和英文；意外的把堆栈写进日志；没有的方法", async () => {
  const one = plugin(`
    kuai.serve({
      known: () => { throw kuai.fail("文件已损坏", { code: kuai.codes.BROKEN, en: "The file is damaged" }); },
      plain: async () => { throw kuai.fail("不行"); },
      limited: () => { throw kuai.fail("请求过于频繁", { code: kuai.codes.BUSY, retry: 30000 }); },
      system: () => require("node:fs").readFileSync("/no/such/file"),
      fetched: () => fetch("data:,x", { signal: AbortSignal.abort() }),
      nothing: () => {},
      circular: () => { const it = {}; it.it = it; return it; },
    });`);
  await one.call("initialize", HELLO);
  assert.deepEqual((await one.call("known")).error, { code: -32009, message: "文件已损坏", data: { en: "The file is damaged" } });
  assert.deepEqual((await one.call("plain")).error, { code: -32000, message: "不行" });
  assert.deepEqual((await one.call("limited")).error, { code: -32006, message: "请求过于频繁", data: { retry_ms: 30000 } });
  // 系统的错 code 是字，不能当协议里的码
  const system = (await one.call("system")).error;
  assert.equal(system.code, -32000);
  assert.match(system.message, /ENOENT/);
  // fetch 的错（DOMException）code 是个小整数，也不是协议里的码
  assert.equal((await one.call("fetched")).error.code, -32000);
  assert.deepEqual((await one.call("nothing")).result, {});
  assert.equal((await one.call("circular")).error.code, -32000);
  assert.equal((await one.call("toString")).error.code, -32601);
  one.child.stdin.end();
  await one.closed;
  assert.match(one.errors(), /system: Error: ENOENT[^]*at /);
  assert.doesNotMatch(one.errors(), /文件已损坏/);
});

test("开着端口、定时器、请求做到一半：关了标准输入也退出，端口放开", async () => {
  const one = plugin(`
    const http = require("node:http");
    let port;
    kuai.serve(
      { port: () => ({ port }), forever: () => new Promise(() => {}) },
      {
        start: () =>
          new Promise((resolve) => {
            const server = http.createServer((request, response) => response.write("…"));
            server.listen(0, "127.0.0.1", () => resolve((port = server.address().port)));
            setInterval(() => {}, 1000);
          }),
      },
    );`);
  await one.call("initialize", HELLO);
  const { port } = (await one.call("port")).result;
  // 一个连着不断的客户端，一个没做完的请求
  const client = net.connect(port, "127.0.0.1");
  client.on("error", () => {});
  client.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
  await new Promise((resolve) => client.once("data", resolve));
  void one.call("forever");
  const since = Date.now();
  one.child.stdin.end();
  assert.equal(await one.closed, 0);
  assert.ok(Date.now() - since < 2000);
  const refused = await new Promise((resolve) => {
    net.connect(port, "127.0.0.1", () => resolve("")).on("error", (err) => resolve(err.code));
  });
  assert.equal(refused, "ECONNREFUSED");
});

test("要停了：还攒着的说完再退；出了错记日志，照样退出", async () => {
  const one = plugin(`kuai.serve({}, { closing: async () => {
    await new Promise((resolve) => setTimeout(resolve, 50));
    kuai.fired("k1", "x".repeat(200_000), 1798114800000);
    throw new Error("坏了");
  } });
  setInterval(() => {}, 1000);`);
  await one.call("initialize", HELLO);
  assert.equal(await one.end(), 0);
  const { params } = await one.next((message) => message.method === "trigger.fired");
  assert.deepEqual([params.key, params.summary.length, params.at], ["k1", 200_000, 1798114800000]);
  assert.match(one.errors(), /closing: Error: 坏了/);
});

test("取消：那个请求的 signal 触发，回已取消；别的请求照做，也不记日志", async () => {
  const one = plugin(`
    const timers = require("node:timers/promises");
    kuai.serve({
      slow: (params, { signal }) => timers.setTimeout(params.ms, { done: true }, { signal }),
      clean: (params, { signal }) =>
        new Promise((resolve, reject) => signal.addEventListener("abort", () => reject(kuai.fail("收拾好了")))),
    });`);
  await one.call("initialize", HELLO);
  one.send({ id: "a", method: "slow", params: { ms: 60000 } });
  one.send({ id: "b", method: "slow", params: { ms: 300 } });
  one.send({ id: "c", method: "clean" });
  one.send({ method: "cancel", params: { id: "a" } });
  one.send({ method: "cancel", params: { id: "c" } });
  // 早就做完的、没有的：不理
  one.send({ method: "cancel", params: { id: 1 } });
  const reply = (id) => one.next((message) => message.id === id);
  assert.deepEqual((await reply("a")).error, { code: -32007, message: "已取消", data: { en: "Canceled" } });
  assert.deepEqual((await reply("c")).error, { code: -32000, message: "收拾好了" });
  assert.deepEqual((await reply("b")).result, { done: true });
  one.child.stdin.end();
  await one.closed;
  assert.equal(one.errors(), "");
});

test("start 抛错：握手回错误，说明原因", async () => {
  const one = plugin(`kuai.serve({}, { start: async () => { throw kuai.fail("端口 47111 被占用"); } });`);
  assert.deepEqual((await one.call("initialize", HELLO)).error, { code: -32000, message: "端口 47111 被占用" });
  one.child.stdin.end();
  await one.closed;
});

test("消息里有 U+2028、一个字拆在两截里、几兆长：都收得全", async () => {
  const one = plugin(`kuai.serve({ echo: ({ text }) => ({ text }) });`);
  await one.call("initialize", HELLO);
  const odd = "前\u2028中\u2029后\u0085尾";
  assert.equal((await one.call("echo", { text: odd })).result.text, odd);

  const bytes = Buffer.from(`${JSON.stringify({ jsonrpc: "2.0", id: "x", method: "echo", params: { text: "筷子" } })}\n`);
  const cut = bytes.indexOf(Buffer.from("筷")) + 1;
  one.write(bytes.subarray(0, cut));
  await new Promise((resolve) => setTimeout(resolve, 50));
  one.write(bytes.subarray(cut));
  assert.equal((await one.next((message) => message.id === "x")).result.text, "筷子");

  const long = "长".repeat(1 << 20);
  assert.equal((await one.call("echo", { text: long })).result.text, long);
  // 半个代理对换掉，别的照原样
  assert.equal((await one.call("echo", { text: "a\ud83db 🚀 \\ud83d \u0001" })).result.text, "a\ufffdb 🚀 \\ud83d \u0001");
  one.child.stdin.end();
  await one.closed;
});

test("顺手写的 console.log 不进标准输出", async () => {
  const one = plugin(`kuai.serve({ noisy: () => { console.log("看看", 1); return { ok: true }; } });`);
  await one.call("initialize", HELLO);
  assert.deepEqual((await one.call("noisy")).result, { ok: true });
  one.child.stdin.end();
  await one.closed;
  assert.match(one.errors(), /看看 1/);
});

test("问 kuaid：答了、报了错、没答；触发、记录变了是通知", async () => {
  const one = plugin(`
    kuai.serve({
      list: async () => ({ list: await kuai.sessions() }),
      report: () => kuai.notice({ kind: "low", title: "满了", text: "/", title_en: "Full" }),
      heard: async () => ({ heard: await kuai.notice({ kind: "low", title: "满了" }) }),
      slow: () => kuai.ask("host.none", {}, 30),
      tell: () => {
        kuai.trouble("k1", kuai.fail("连不上", { en: "Offline" }));
        kuai.trouble("k1");
        kuai.fired("k1", "GET /");
        kuai.output("s1", "a\\n");
        kuai.output("s1", "");
        kuai.dirty({ session: "t1" });
      },
    });`);
  await one.call("initialize", HELLO);
  one.send({ id: "a", method: "list" });
  const sessions = await one.next((message) => message.method === "host.sessions");
  one.send({ id: sessions.id, result: { sessions: [{ id: "t1" }] } });
  assert.deepEqual((await one.next((message) => message.id === "a")).result, { list: [{ id: "t1" }] });

  one.send({ id: "b", method: "report" });
  const notice = await one.next((message) => message.method === "host.notice");
  assert.deepEqual(notice.params, { kind: "low", title: "满了", text: "/", title_en: "Full" });
  one.send({ id: notice.id, error: { code: -32602, message: "没有这种通知类型", data: { en: "No such kind" } } });
  assert.deepEqual((await one.next((message) => message.id === "b")).error, { code: -32602, message: "没有这种通知类型", data: { en: "No such kind" } });

  for (const heard of [true, false]) {
    one.send({ id: "h", method: "heard" });
    const asked = await one.next((message) => message.method === "host.notice");
    one.send({ id: asked.id, result: { heard } });
    assert.deepEqual((await one.next((message) => message.id === "h")).result, { heard });
  }

  assert.equal((await one.call("slow")).error.code, -32003);
  await one.call("tell");
  const state = () => one.next((message) => message.method === "trigger.state").then((message) => message.params);
  assert.deepEqual(await state(), { key: "k1", error: { code: -32000, message: "连不上", data: { en: "Offline" } } });
  assert.deepEqual(await state(), { key: "k1" });
  assert.deepEqual((await one.next((message) => message.method === "trigger.fired")).params, { key: "k1", summary: "GET /" });
  assert.deepEqual((await one.next((message) => message.method === "records.dirty")).params, { at: { session: "t1" } });
  assert.deepEqual(one.left("step.output").map((message) => message.params), [{ key: "s1", text: "a\n" }]);
  one.child.stdin.end();
  await one.closed;
});

test("问用户、报进度、存密钥：带着请求里的记号；取消了这个请求也是取消", async () => {
  const one = plugin(`
    kuai.serve({
      code: async ({ by }) => {
        kuai.progress(by, { text: "登录", done: 1, total: 2 });
        const { code } = await kuai.askUser(by, { title: "验证码", fields: [{ id: "code", label: "验证码" }] });
        await kuai.keep.set("token", code);
        return { was: await kuai.keep.get("none"), gone: await kuai.keep.delete("token") };
      },
    });`);
  await one.call("initialize", HELLO);
  const start = (id, by) => one.send({ id, method: "code", params: { by } });
  const next = async (method, result) => {
    const message = await one.next((message) => message.method === method);
    if (result) one.send({ id: message.id, ...result });
    return message.params;
  };
  start("a", { lang: "zh-CN", client: "desktop", ask: "k1" });
  assert.deepEqual(await next("host.progress"), { text: "登录", done: 1, total: 2, ask: "k1" });
  const asked = await next("host.ask", { result: { values: { code: "123" } } });
  assert.deepEqual(asked, { title: "验证码", fields: [{ id: "code", label: "验证码" }], ask: "k1" });
  assert.deepEqual(await next("host.keep.set", { result: {} }), { id: "token", value: "123" });
  assert.deepEqual(await next("host.keep.get", { result: { value: null } }), { id: "none" });
  assert.deepEqual(await next("host.keep.delete", { result: {} }), { id: "token" });
  assert.deepEqual((await one.next((message) => message.id === "a")).result, { was: null, gone: {} });

  // 没人在场：不报进度，问了就是取消
  start("b", { lang: "zh-CN" });
  const cancelled = { code: -32007, message: "已取消", data: { en: "Canceled" } };
  assert.equal((await next("host.ask", { error: cancelled })).ask, "");
  assert.deepEqual((await one.next((message) => message.id === "b")).error, cancelled);
  one.child.stdin.end();
  await one.closed;
  assert.equal(one.errors(), "");
});

test("开发文档：代码都读得进去，SDK 那一段运行得了，每个函数都写到了", async () => {
  const docs = path.join(__dirname, "..", "docs");
  const code = (file) => [...fs.readFileSync(path.join(docs, file), "utf8").matchAll(/^```js(?: main\.js)?\r?\n([\s\S]*?)^```/gm)].map((found) => found[1]);
  for (const block of fs.readdirSync(docs).flatMap(code)) new vm.Script(`(async () => {${block}\n})`);

  for (const [file, sdk] of [["protocol.md", SDK], ["session.md", JSONL]]) {
    const about = fs.readFileSync(path.join(docs, file), "utf8");
    for (const name of Object.keys(require(sdk))) assert.match(about, new RegExp(`\\b${name}\\b`), `${file} 没写 ${name}`);
  }

  const [example] = code("protocol.md");
  const server = http.createServer((_, reply) => reply.end()).listen(0, "127.0.0.1");
  await new Promise((resolve) => server.on("listening", resolve));
  const one = plugin(example.replace('"./kuai.js"', JSON.stringify(SDK)));
  await one.call("initialize", { ...HELLO, settings: { server: `http://127.0.0.1:${server.address().port}/` } });
  const target = { kind: "file", path: "/srv/a.txt" };
  assert.deepEqual((await one.call("command.run", { command: "hello", target, by: { lang: "zh-CN" } })).result, { message: "/srv/a.txt" });
  one.child.stdin.end();
  await one.closed;
  server.close();
});

test("网页：只认带着那一段的，WebSocket 也是；关了连着的断开", async () => {
  const { webPage } = require(SDK);
  const page = await webPage((req, res) => res.end(`${req.method} ${req.url}`), {
    height: 240,
    socket: (req, socket) => socket.write(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n${req.url}`),
  });
  const { port, path: at, height } = page.web;
  assert.equal(height, 240);
  assert.match(at, /^\/[0-9a-f]{48}\/$/);
  const get = (url, headers = {}) =>
    new Promise((resolve, reject) => {
      const request = http.get({ host: "127.0.0.1", port, path: url, headers }, (reply) => {
        let body = "";
        reply.on("data", (some) => (body += some)).on("end", () => resolve([reply.statusCode, body]));
      });
      request.on("upgrade", (_, socket, head) => {
        let body = head.toString();
        socket.on("data", (some) => (body += some)).on("close", () => resolve(["closed", body])).on("error", () => {});
        setTimeout(() => page.close(), 50);
      });
      request.on("error", (err) => resolve([err.code]));
    });
  assert.deepEqual(await get(`${at}app.js?v=1`), [200, "GET /app.js?v=1"]);
  assert.deepEqual(await get(at), [200, "GET /"]);
  for (const wrong of ["/", at.slice(0, -1), `/${"0".repeat(48)}/`, `/x${at}`]) assert.deepEqual(await get(wrong), [403, ""]);
  const upgrade = { Connection: "Upgrade", Upgrade: "websocket" };
  assert.deepEqual(await get("/socket", upgrade), ["ECONNRESET"]);
  assert.deepEqual(await get(`${at}socket`, upgrade), ["closed", "/socket"]);
  assert.deepEqual(await get(at), ["ECONNREFUSED"]);
});

/** 一个空着的、`fetch` 不肯连的端口。 */
async function blocked() {
  for (const port of [10080, 6697, 6679, 6669, 6668, 6667, 6666, 6665, 6566, 6000, 5061, 5060, 4190, 4045, 3659]) {
    const server = net.createServer();
    const free = await new Promise((resolve) => server.once("error", () => resolve(false)).listen(port, "127.0.0.1", () => resolve(true)));
    if (free) return new Promise((resolve) => server.close(() => resolve(port)));
  }
  throw new Error("没有空着的");
}

test("网页：分到浏览器不肯连的端口，换一个", async () => {
  const { webPage } = require(SDK);
  const first = await blocked();
  const { listen } = net.Server.prototype;
  const asked = [];
  net.Server.prototype.listen = function (port, ...rest) {
    asked.push(port);
    return listen.call(this, asked.length === 1 ? first : port, ...rest);
  };
  const page = await webPage((_, res) => res.end("好")).finally(() => (net.Server.prototype.listen = listen));
  assert.deepEqual(asked, [0, 0]);
  assert.notEqual(page.web.port, first);
  assert.equal(await (await fetch(`http://127.0.0.1:${page.web.port}${page.web.path}`)).text(), "好");
  page.close();
});

test("fetch：不肯连的端口也连，别的照原来的规矩", async (t) => {
  const kuai = require(SDK);
  const port = await blocked();
  const at = `http://127.0.0.1:${port}`;
  const got = [];
  const server = http.createServer((req, res) => {
    let text = "";
    req.on("data", (some) => (text += some)).on("end", () => {
      got.push([req.method, req.url, text, req.headers.authorization, req.headers["content-type"]]);
      if (req.url === "/none") return res.writeHead(204).end();
      if (req.url === "/away") return res.writeHead(302, { Location: `http://localhost:${port}/there` }).end();
      if (req.url === "/loop") return res.writeHead(302, { Location: "/loop" }).end();
      if (req.url === "/silent") return;
      res.writeHead(201, { "Content-Type": "application/json", "X-One": "1" });
      res.write('{"好":');
      if (req.url !== "/half") res.end("1}");
    });
  });
  await new Promise((resolve) => server.listen(port, resolve));
  t.after(() => (server.closeAllConnections?.(), server.close()));
  await assert.rejects(fetch(at), ({ cause }) => /bad port/.test(cause.message));

  const init = { method: "POST", headers: { Authorization: "Bearer x" }, body: JSON.stringify({ a: "二" }) };
  const reply = await kuai.fetch(`${at}/one`, init);
  assert.deepEqual([reply.status, reply.ok, reply.headers.get("x-one")], [201, true, "1"]);
  assert.deepEqual(await reply.json(), { 好: 1 });
  assert.deepEqual(got.pop().slice(0, 4), ["POST", "/one", '{"a":"二"}', "Bearer x"]);
  assert.equal((await kuai.fetch(`${at}/none`)).status, 204);

  // 跳转：自己看的照给；跟着走的去别的网站不带口令，POST 变成 GET
  got.length = 0;
  const moved = await kuai.fetch(`${at}/away`, { ...init, redirect: "manual" });
  assert.deepEqual([moved.status, moved.headers.get("location")], [302, `http://localhost:${port}/there`]);
  assert.equal((await kuai.fetch(`${at}/away`, init)).status, 201);
  assert.deepEqual(got.at(-1), ["GET", "/there", "", undefined, undefined]);
  await assert.rejects(kuai.fetch(`${at}/loop`), ({ cause }) => /redirect/.test(cause.message));

  // 到时间、取消：报的是原因。还没回答的、读到一半的都一样
  await assert.rejects(kuai.fetch(`${at}/silent`, { signal: AbortSignal.timeout(50) }), { name: "TimeoutError" });
  const half = await kuai.fetch(`${at}/half`, { signal: AbortSignal.timeout(300) });
  await assert.rejects(half.text(), { name: "TimeoutError" });
  server.closeAllConnections?.();
  await new Promise((resolve) => server.close(resolve));
  await assert.rejects(kuai.fetch(at), ({ cause }) => cause.code === "ECONNREFUSED" || cause.errors?.[0].code === "ECONNREFUSED");
});

test("WebSocket：收发文字、二进制、分几段的，答 ping；对方关了、说错了话断开", async () => {
  const { webPage, webSocket } = require(SDK);
  const page = await webPage(() => {}, {
    socket(req, socket, head) {
      const ws = webSocket(req, socket, head);
      ws?.on("data", (one) => ws.write(typeof one === "string" ? `${one}！` : one)).on("close", () => gone(req.url));
    },
  });
  let gone;
  const { port, path: at } = page.web;
  const frame = (first, body, mask = true) => {
    const long = Buffer.alloc(body.length > 65535 ? 10 : body.length > 125 ? 4 : 2);
    long[0] = first;
    long[1] = (mask ? 128 : 0) | (body.length > 65535 ? 127 : body.length > 125 ? 126 : body.length);
    if (long.length === 4) long.writeUInt16BE(body.length, 2);
    if (long.length === 10) long.writeBigUInt64BE(BigInt(body.length), 2);
    const key = Buffer.from([1, 2, 3, 4]);
    return Buffer.concat(mask ? [long, key, body.map((byte, i) => byte ^ key[i & 3])] : [long, body]);
  };
  /** 握手的同时把 `sent` 一起发过去，回收到的全部。 */
  const talk = (sent, headers = {}) =>
    new Promise((resolve) => {
      const parts = [];
      const socket = net.connect(port, "127.0.0.1", () => {
        const all = { "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Version": 13, ...headers };
        const lines = Object.entries(all).map(([name, value]) => `${name}: ${value}\r\n`);
        const hello = `GET ${at}ws HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n${lines.join("")}\r\n`;
        socket.write(Buffer.concat([Buffer.from(hello), ...sent]));
      });
      socket.on("data", (part) => parts.push(part)).on("error", () => {});
      socket.on("close", () => resolve(Buffer.concat(parts)));
    });
  const closed = new Promise((resolve) => (gone = resolve));
  const big = Buffer.alloc(70_000, "k");
  const bye = frame(0x88, Buffer.from([3, 232]));
  const got = await talk([
    frame(0x81, Buffer.from("你好")),
    frame(0x01, Buffer.from("分")),
    frame(0x89, Buffer.from("p")),
    frame(0x80, Buffer.from("段")),
    frame(0x82, big),
    bye,
  ], { "Sec-WebSocket-Protocol": "binary, base64" });
  const [head, body] = [got.subarray(0, got.indexOf("\r\n\r\n")).toString(), got.subarray(got.indexOf("\r\n\r\n") + 4)];
  assert.match(head, /^HTTP\/1\.1 101 /);
  // RFC 6455 里的例子
  assert.match(head, /Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK\+xOo=/);
  assert.match(head, /Sec-WebSocket-Protocol: binary$/m);
  const plain = (first, what) => frame(first, Buffer.from(what), false);
  // ping 的回答插在哪里都行
  const pong = plain(0x8a, "p");
  const where = body.indexOf(pong);
  assert.ok(where >= 0);
  const rest = Buffer.concat([body.subarray(0, where), body.subarray(where + pong.length)]);
  assert.deepEqual(rest, Buffer.concat([plain(0x81, "你好！"), plain(0x81, "分段！"), plain(0x82, big), plain(0x88, [3, 232])]));
  assert.equal(await closed, "/ws");
  // 没蒙着的不收；缺了要紧的头不答应
  assert.ok(!(await talk([plain(0x81, "x")])).includes("x！"));
  assert.match((await talk([], { "Sec-WebSocket-Version": 8 })).toString(), /^HTTP\/1\.1 400 /);
  page.close();
});

test("网页的处理函数抛错：回 500、断开，插件不退出", async () => {
  const one = plugin(`
    let page;
    kuai.serve({
      open: async () => {
        page = await kuai.webPage(
          (req, res) => {
            if (req.url === "/ok") return res.end("好");
            if (req.url === "/half") res.write("一半");
            if (req.url === "/late") return new Promise((_, reject) => setTimeout(reject, 5, new Error("迟到的")));
            throw new Error("坏了");
          },
          { socket: () => { throw new Error("也坏了"); } },
        );
        return page.web;
      },
    });`);
  await one.call("initialize", HELLO);
  const { port, path: at } = (await one.call("open")).result;
  const get = (url, headers = {}) =>
    new Promise((resolve) => {
      const request = http.get({ host: "127.0.0.1", port, path: at + url, headers }, (reply) => {
        reply.on("data", () => {}).on("end", () => resolve(reply.statusCode)).on("error", (err) => resolve(err.code));
      });
      request.on("error", (err) => resolve(err.code));
    });
  assert.equal(await get("bad"), 500);
  assert.equal(await get("late"), 500);
  assert.equal(await get("half"), "ECONNRESET");
  assert.equal(await get("x", { Connection: "Upgrade", Upgrade: "websocket" }), "ECONNRESET");
  assert.equal(await get("ok"), 200);
  one.child.stdin.end();
  await one.closed;
  assert.match(one.errors(), /坏了[^]*迟到的[^]*也坏了/);
});

test("运行程序：参数、退出码、输入、几个里头一个有的；没有的说清楚", async () => {
  const { run } = require(SDK);
  const show = "process.stdin.on('data', (some) => process.stdout.write(some)).on('end', () => { process.stderr.write([JSON.stringify(process.argv.slice(1)), process.env.WORD, process.cwd()].join(' ')); process.exitCode = 3; })";
  const odd = ["a b", 'c"d', "e%PATH%f", "&|<>^", "尾\\", ""];
  const cwd = fs.realpathSync(os.tmpdir());
  const one = await run(["kuai-no-such", process.execPath], ["-e", show, ...odd], { input: "进", env: { WORD: "好" }, cwd });
  assert.deepEqual(one, { file: process.execPath, code: 3, stdout: "进", stderr: `${JSON.stringify(odd)} 好 ${cwd}` });
  assert.ok(Buffer.isBuffer((await run(process.execPath, ["-v"], { encoding: "buffer" })).stdout));
  await assert.rejects(run(["kuai-no-such", "kuai-none"]), { message: "未找到命令 kuai-no-such", en: "Command not found: kuai-no-such", code: -32012 });
  await assert.rejects(run(process.execPath, [], { cwd: path.join(cwd, "没有的") }), { message: /^目录不存在/, code: -32012 });
});

test("运行程序：不认当前目录里同名的；npm 装的命令也起得来", async (t) => {
  const { run } = require(SDK);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai sdk-"));
  const windows = process.platform === "win32";
  // 和 npm 生成的一个写法
  fs.writeFileSync(path.join(dir, "show.js"), "console.log(JSON.stringify(process.argv.slice(2)))");
  const shim = path.join(dir, windows ? "kuai-shown.cmd" : "kuai-shown");
  fs.writeFileSync(shim, windows ? `@"${process.execPath}" "%~dp0\\show.js" %*\r\n` : `#!/bin/sh\nexec "${process.execPath}" "$(dirname "$0")/show.js" "$@"\n`, { mode: 0o755 });
  await assert.rejects(run("kuai-shown", [], { cwd: dir }), { code: -32012 });
  const odd = ["a b", "&|<>^!()", "尾\\", "", "--flag=x"];
  const env = { PATH: [dir, process.env.PATH].join(path.delimiter) };
  const one = await run("kuai-shown", odd, { env });
  assert.equal(one.file, shim);
  assert.deepEqual(JSON.parse(one.stdout), odd);
  if (windows) await assert.rejects(run("kuai-shown", ["%PATH%"], { env }), { code: -32602 });
});

test("运行程序：到时候没做完、kuaid 不等了，连它起的一起结束，马上回", async () => {
  const { run } = require(SDK);
  const mark = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-")), "pid");
  const forever = `require("node:fs").writeFileSync(${JSON.stringify(mark)}, String(process.pid)); setInterval(() => {}, 1000)`;
  const gone = async () => {
    const pid = Number(fs.readFileSync(mark, "utf8"));
    for (let at = 0; at < 100; at += 1) {
      try {
        process.kill(pid, 0);
      } catch {
        return true;
      }
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return false;
  };
  const started = () => fs.existsSync(mark) && fs.readFileSync(mark, "utf8") !== "";
  // 电脑忙时 node 起得慢：到时候了还没写下编号的，放长再来
  for (let limit = 700; !started() && limit < 60000; limit *= 4) {
    await assert.rejects(run(process.execPath, ["-e", forever], { timeout: limit }), { message: `${process.execPath} 没有响应`, code: -32003 });
  }
  assert.ok(await gone());
  fs.rmSync(mark);
  const stop = new AbortController();
  let since = 0;
  const watch = setInterval(() => {
    if (!started()) return;
    clearInterval(watch);
    since = Date.now();
    stop.abort();
  }, 20);
  const nested = `require("node:child_process").spawn(process.execPath, ["-e", ${JSON.stringify(forever)}], { stdio: "ignore" }); setInterval(() => {}, 1000)`;
  await assert.rejects(run(process.execPath, ["-e", nested], { signal: stop.signal }), { name: "AbortError" });
  assert.ok(Date.now() - since < 5000);
  assert.ok(await gone());
  await assert.rejects(run(process.execPath, [], { signal: stop.signal }), { name: "AbortError" });
});

test("页面：只发变了的，点了、到时候了自己再问一遍，关了就停", async () => {
  const one = plugin(`
    const all = ["甲"];
    const pages = kuai.pages({
      list: {
        show: async (view) => {
          await null;
          return { title: "清单", side: [{ id: "a", text: "甲" }], blocks: [{ kind: "text", text: view.item + all.join() }] };
        },
        actions: {
          add: ({ values, item }, view) => {
            all.push(values.text);
            return { message: [item, view.item].join("/") };
          },
        },
        close: (view) => kuai.notify("closed", { key: view.key, left: pages.views().length }),
      },
      clock: { every: 20, show: (view) => ({ blocks: [{ kind: "text", text: String((view.n = (view.n ?? 0) + 1)) }] }) },
      web: { show: () => kuai.webPage((req, res) => res.end("好")) },
      bad: { show: (view) => { if (view.item) throw new Error("坏了"); } },
    });
    kuai.serve({ ...pages.methods, refresh: () => pages.refresh() }, { on: pages.on });`);
  await one.call("initialize", HELLO);
  const by = { lang: "zh-CN" };
  const text = (text) => [{ kind: "text", text }];
  const side = [{ id: "a", text: "甲" }];
  assert.deepEqual((await one.call("view.open", { key: "1", page: "list", by })).result, { item: "", title: "清单", side, blocks: text("甲") });
  assert.deepEqual((await one.call("view.open", { key: "2", panel: "list", item: "a", by })).result.blocks, text("a甲"));
  const changed = async () => (await one.next((message) => message.method === "view.changed")).params;
  // 点了左栏：只发变了的，在回答之前
  one.send({ id: "s", method: "view.select", params: { key: "1", item: "a" } });
  const first = await one.next((message) => message.id === "s" || message.method === "view.changed");
  assert.deepEqual(first.params, { key: "1", item: "a", blocks: text("a甲") });
  assert.deepEqual((await one.next((message) => message.id === "s")).result, { item: "a" });
  // 一处改了，开着的都变
  const done = await one.call("view.action", { key: "2", action: "add", item: "r", values: { text: "乙" }, by });
  assert.deepEqual(done.result, { message: "r/a" });
  assert.deepEqual([await changed(), await changed()], ["1", "2"].map((key) => ({ key, blocks: text("a甲,乙") })));
  // 没变的不发
  await one.call("refresh");
  assert.equal((await one.call("view.action", { key: "1", action: "no", by })).error.code, -32012);
  assert.equal((await one.call("view.open", { key: "3", page: "none", by })).error.code, -32012);
  one.send({ method: "view.close", params: { key: "1" } });
  assert.deepEqual((await one.next((message) => message.method !== undefined)).params, { key: "1", left: 1 });
  assert.equal((await one.call("view.select", { key: "1", item: "" })).error.code, -32012);
  // 开着才隔一阵问一遍
  await one.call("view.open", { key: "4", page: "clock", by });
  assert.deepEqual(await changed(), { key: "4", blocks: text("2") });
  one.send({ method: "view.close", params: { key: "4" } });
  // 网页：关了就不听了，不因为 refresh 重开
  const { web } = (await one.call("view.open", { key: "5", page: "web", by })).result;
  await one.call("refresh");
  const status = () => new Promise((resolve) => http.get({ host: "127.0.0.1", port: web.port, path: web.path }, (reply) => resolve(reply.resume().statusCode)).on("error", (err) => resolve(err.code)));
  assert.equal(await status(), 200);
  one.send({ method: "view.close", params: { key: "5" } });
  await one.call("refresh");
  assert.equal(await status(), "ECONNREFUSED");
  // 一次出错不影响下一次
  await one.call("view.open", { key: "6", page: "bad", by });
  assert.equal((await one.call("view.select", { key: "6", item: "x" })).error.message, "坏了");
  assert.deepEqual((await one.call("view.select", { key: "6", item: "" })).result, { item: "" });
  one.child.stdin.end();
  await one.closed;
});

test("数据目录：存下读得回，留着上一份；坏了的改名留着、用上一份；读不了的说出来，不当成没有", async () => {
  const data = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-")), "data");
  const one = plugin(
    `kuai.serve({
      put: ({ value }) => kuai.save("a.json", value),
      get: () => ({ value: kuai.load("a.json", null), none: kuai.load("b.json", []), dir: kuai.dataDir() }),
      folder: () => kuai.load("c.json", null),
    });`,
    { KUAI_PLUGIN_DATA: data },
  );
  await one.call("initialize", HELLO);
  await one.call("put", { value: { n: 1 } });
  await one.call("put", { value: { n: 2 } });
  assert.deepEqual((await one.call("get")).result, { value: { n: 2 }, none: [], dir: data });
  const names = () => fs.readdirSync(data).sort();
  assert.deepEqual(names(), ["a.json", "a.json.bak"]);
  // 写到一半断了电
  const file = path.join(data, "a.json");
  fs.writeFileSync(file, '{"n": 3, "m');
  const value = async () => (await one.call("get")).result.value;
  assert.deepEqual([await value(), await value()], [{ n: 1 }, { n: 1 }]);
  assert.deepEqual(names(), ["a.json", "a.json.broken"]);
  assert.equal(fs.readFileSync(`${file}.broken`, "utf8"), '{"n": 3, "m');
  // 两份都坏了
  fs.writeFileSync(file, "\0\0\0");
  fs.writeFileSync(`${file}.bak`, "");
  assert.equal(await value(), null);
  assert.deepEqual(names(), ["a.json.broken"]);
  fs.mkdirSync(path.join(data, "c.json"));
  assert.match((await one.call("folder")).error.message, /^无法读取 .*c\.json：/);
  one.child.stdin.end();
  await one.closed;
  fs.rmSync(path.dirname(data), { recursive: true });
});

test("数据目录：正被别的程序占着的等它放开；一直不放的报错，原来的还在", { skip: process.platform !== "win32" }, async () => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-"));
  const file = path.join(data, "a.json");
  const one = plugin(`kuai.serve({ put: ({ value }) => kuai.save("a.json", value), get: () => ({ value: kuai.load("a.json", null) }) });`, { KUAI_PLUGIN_DATA: data });
  await one.call("initialize", HELLO);
  await one.call("put", { value: 1 });
  /** 另一个程序独占着打开 `ms` 毫秒：开好了才回，回它的进程。 */
  const hold = (ms) =>
    new Promise((resolve) => {
      const script = `$f = [IO.File]::Open('${file}', 'Open', 'ReadWrite', 'None'); 'held'; Start-Sleep -Milliseconds ${ms}; $f.Close()`;
      const held = spawn("powershell.exe", ["-NoProfile", "-Command", script], { windowsHide: true });
      held.stdout.once("data", () => resolve(held));
    });
  await hold(300);
  assert.deepEqual((await one.call("get")).result, { value: 1 });
  await hold(300);
  assert.deepEqual((await one.call("put", { value: 2 })).result, {});
  const held = await hold(60_000);
  assert.match((await one.call("get")).error.message, /^无法读取 .*a\.json：/);
  assert.match((await one.call("put", { value: 3 })).error.message, /^无法写入 .*a\.json：/);
  held.kill();
  assert.deepEqual((await one.call("get")).result, { value: 2 });
  one.child.stdin.end();
  await one.closed;
});

/** 临时目录里的一个记录文件，写着 `list`。 */
function record(...list) {
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-")), "one.jsonl");
  fs.writeFileSync(file, jsonl(list));
  return file;
}
const jsonl = (list) => list.map((one) => `${JSON.stringify(one)}\n`).join("");
const add = (file, ...list) => fs.appendFileSync(file, jsonl(list));

/** 一行一条 {id, text}，编号一样的是改了原来那条，`boom` 的读不了。读过哪几条记在 `seen` 里。 */
const plain = (seen = []) => (items) => ({
  add({ id, text, boom }) {
    if (boom) throw new Error("读不了");
    seen.push(id);
    items.put({ id, text });
    items.info = { turn: items.list.length };
  },
});
const texts = (answer) => answer.items.map((item) => `${item.id}${item.rev} ${item.text}`);
/** 从上一次的回答 `last` 往后追。 */
const tail = (books, file, last) => books.read(file, { mode: "tail", gen: last.gen, tail: last.tail });

test("记录：接着往后读，只给变了的；没写完的一行等写完再给", async () => {
  const books = new Books(plain());
  const file = record({ id: "a", text: "甲" });
  let last = await books.read(file, { mode: "open" });
  assert.deepEqual([last.state, texts(last), last.more_before, last.info], ["ok", ["a1 甲"], false, { turn: 1 }]);

  fs.appendFileSync(file, '{"id":"b","te');
  last = await tail(books, file, last);
  assert.deepEqual(texts(last), []);
  fs.appendFileSync(file, 'xt":"乙"}\n写坏了的一行\n\n');
  last = await tail(books, file, last);
  assert.deepEqual([texts(last), last.info], [["b1 乙"], { turn: 2 }]);

  // 一次读里改了两回只算一回；写了一样的不算改
  add(file, { id: "a", text: "甲一" }, { id: "a", text: "甲二" }, { id: "b", text: "乙" });
  last = await tail(books, file, last);
  assert.deepEqual([texts(last), last.info], [["a2 甲二"], undefined]);
  assert.deepEqual(texts(await tail(books, file, last)), []);
  assert.deepEqual(texts(await books.read(file, { mode: "open" })), ["a2 甲二", "b1 乙"]);
});

test("记录：往前翻页；位置认不得、换了一代的说清楚", async () => {
  const books = new Books(plain());
  const file = record(...[1, 2, 3, 4, 5].map((n) => ({ id: `${n}`, text: "字" })));
  const last = await books.read(file, { mode: "open", limit: 2 });
  assert.deepEqual([texts(last), last.more_before], [["41 字", "51 字"], true]);
  const before = (head, gen = last.gen) => books.read(file, { mode: "before", gen, head, limit: 2 });
  const page = await before(last.head);
  assert.deepEqual([texts(page), page.more_before], [["21 字", "31 字"], true]);
  const first = await before(page.head);
  assert.deepEqual([texts(first), first.more_before], [["11 字"], false]);
  // 没给过的那几条改了也不说
  add(file, { id: "1", text: "改了" });
  assert.deepEqual(texts(await tail(books, file, last)), []);
  assert.equal((await before("99")).state, "cursor");
  assert.equal((await tail(books, file, { gen: last.gen, tail: "x" })).state, "cursor");
  const other = await before(last.head, "以前的");
  assert.deepEqual([other.state, other.gen, texts(other)], ["ok", last.gen, []]);
});

test("记录：文件被重写、换掉、删掉", async () => {
  const books = new Books(plain());
  const file = record({ id: "a", text: "甲" }, { id: "b", text: "乙" });
  let last = await books.read(file, { mode: "open" });

  // 先写到旁边再换过来的：前面的一样，还是同一代，只给多出来的、改了的
  fs.writeFileSync(`${file}.new`, jsonl([{ id: "a", text: "甲" }, { id: "b", text: "乙一" }, { id: "c", text: "丙" }]));
  fs.renameSync(`${file}.new`, file);
  const more = await tail(books, file, last);
  assert.deepEqual([more.gen, texts(more)], [last.gen, ["b2 乙一", "c1 丙"]]);

  // 前面的不一样了：换一代
  fs.writeFileSync(file, jsonl([{ id: "x", text: "从头来过，写得比原来的还长一点，免得只看长短就当是接着写的" }, { id: "y", text: "字" }]));
  const stale = await tail(books, file, more);
  assert.deepEqual([stale.gen === more.gen, texts(stale)], [false, []]);
  last = await books.read(file, { mode: "open" });
  assert.deepEqual(last.items.map((item) => item.id), ["x", "y"]);

  fs.unlinkSync(file);
  assert.equal((await tail(books, file, last)).state, "gone");
  // 没读到过的：没在跑的是记录没了，运行中的是还没说第一句话
  const at = { session: "t1", run: 1 };
  const never = path.join(path.dirname(file), "never.jsonl");
  for (const none of [never, ""]) {
    assert.equal((await books.read(none, { mode: "open" })).state, "gone");
    assert.equal((await books.read(none, { mode: "open", at })).state, "ok");
  }
  require("./jsonl.js").unwatch("t1");
});

test("记录：接不上的从头再读，先挑哪几条算数", async () => {
  // `restart` 的一条起重新算，前面的都不要
  const books = new Books((items) => ({
    pick: (all) => all.slice(Math.max(0, all.findLastIndex((one) => one.restart))),
    add({ id, text, restart }) {
      if (restart && items.list.length > 0) return false;
      items.put({ id, text });
      return true;
    },
  }));
  const file = record({ id: "a", text: "甲" });
  const last = await books.read(file, { mode: "open" });
  add(file, { id: "b", text: "乙", restart: true }, { id: "c", text: "丙" });
  assert.notEqual((await tail(books, file, last)).gen, last.gen);
  assert.deepEqual(texts(await books.read(file, { mode: "open" })), ["b1 乙", "c1 丙"]);
});

test("记录：先留着的，后面写了接着的不算，停下了再定", async () => {
  // `maybe` 的可能还有下文：下一条顶掉它
  const at = { session: "t1", run: 1 };
  const books = new Books((items) => {
    let held = null;
    return {
      add({ id, text, maybe }) {
        held = maybe ? { id, text } : null;
        if (!maybe) items.put({ id, text });
      },
      end(stopped) {
        items.open = held !== null && !stopped;
        if (held && stopped) items.put(held);
      },
    };
  });
  const file = record({ id: "a", text: "甲" }, { id: "b", text: "错了", maybe: true });
  const first = await books.read(file, { mode: "open", at });
  assert.deepEqual([texts(first), first.open_turn], [["a1 甲"], true]);
  add(file, { id: "c", text: "丙" }, { id: "d", text: "又错了", maybe: true });
  const second = await tail(books, file, first);
  // 没说停没停的，照有没有在跑：没带 `at` 的算停着
  assert.deepEqual([texts(second), second.open_turn], [["c1 丙", "d1 又错了"], false]);
  add(file, { id: "e", text: "还是错", maybe: true });
  const live = (last, stopped) => books.read(file, { mode: "tail", gen: last.gen, tail: last.tail, at }, stopped);
  const third = await live(second);
  assert.deepEqual([texts(third), third.open_turn], [[], true]);
  // 文件没再变，画面上看到停了
  const fourth = await live(third, true);
  assert.deepEqual([texts(fourth), fourth.open_turn, fourth.gen], [["e1 还是错"], false, first.gen]);
  assert.deepEqual(texts(await live(fourth, true)), []);
  require("./jsonl.js").unwatch("t1");
});

test("记录：读到一半出了错，改好以后接得上", async () => {
  const seen = [];
  const books = new Books(plain(seen));
  const file = record({ id: "a", text: "甲" });
  const last = await books.read(file, { mode: "open" });
  add(file, { id: "b", text: "乙" }, { boom: true });
  for (const _ of [1, 2]) await assert.rejects(tail(books, file, last), /读不了/);
  fs.writeFileSync(file, jsonl([{ id: "a", text: "甲" }, { id: "b", text: "乙" }, { id: "c", text: "丙" }]));
  assert.deepEqual(texts(await tail(books, file, last)), ["b1 乙", "c1 丙"]);
});

test("记录：几兆长的一行、断在字中间的读得全；同时来的几次只读一遍", async () => {
  const seen = [];
  const books = new Books(plain(seen));
  const long = "长".repeat(3_000_000);
  const file = record({ id: "a", text: "短" }, { id: "b", text: long }, { id: "c", text: "尾" });
  const answers = await Promise.all([1, 2, 3].map(() => books.read(file, { mode: "open" })));
  for (const { items } of answers) assert.deepEqual(items.map((item) => item.text === long || item.text), ["短", true, "尾"]);
  assert.deepEqual(seen, ["a", "b", "c"]);
});

test("搜对话：从新往旧，够了、到时间了先回，接着要不漏不重", async () => {
  const talk = (items) => ({ add: ({ id, kind, text }) => items.put({ id, kind, text }) });
  const said = (text, kind = "user") => record({ id: "a", kind: "tool", text: "工具里的重试" }, { id: "b", kind, text });
  // 前面垫够一截，要找的字正好断在两截中间
  const cut = 4 * 1024 * 1024 - Buffer.byteLength('{"id":"b","kind":"user","text":"') - 4;
  const files = [
    { file: said("失败要重试"), updated: 50 },
    { file: said("没有"), updated: 40 },
    { file: said('say "RETRY\\now"', "assistant"), updated: 40 },
    { file: record({ id: "b", kind: "user", text: `${"x".repeat(cut)}重试` }), updated: 30 },
    { file: path.join(os.tmpdir(), "kuai-none.jsonl"), updated: 20 },
    { file: said("Ёлка 重试"), updated: 10 },
  ];
  const find = (ask) => search({ limit: 9, ms: 60000, ...ask }, files, talk, ({ updated }) => ({ ref: { conversation: String(updated) }, title: "" }));
  const of = ({ sessions }) => sessions.map((one) => one.updated);

  const all = await find({ query: "重试" });
  assert.deepEqual([of(all), all.until], [[50, 30, 10], undefined]);
  assert.deepEqual(all.sessions[0].hits, [{ item: "b", role: "user", text: "失败要重试" }]);
  // 长的只给命中前后一段
  assert.equal(all.sessions[1].hits[0].text, `${"x".repeat(300)}重试`);
  // 不分大小写，引号、反斜杠照字面
  assert.deepEqual(of(await find({ query: '"retry\\N' })), [40]);
  assert.deepEqual(of(await find({ query: " ёЛКА " })), [10]);
  assert.deepEqual(await find({ query: " " }), { sessions: [] });

  // 同一时刻的不拆开
  const first = await find({ query: "重试", limit: 1 });
  assert.deepEqual([of(first), first.until], [[50], 50]);
  const second = await find({ query: "重试", before: 50, ms: 0 });
  assert.deepEqual([of(second), second.until], [[], 40]);
  const rest = await find({ query: "重试", before: 40 });
  assert.deepEqual([of(rest), rest.until], [[30, 10], undefined]);
});

test("搜对话：把字写成 \\u 的也找得到；一份读不了的不耽误别的", async () => {
  const written = (text) => {
    const file = record();
    fs.writeFileSync(file, text);
    return file;
  };
  const files = [
    { file: record({ boom: true, text: "重试" }), updated: 50 },
    { file: written('{"id":"a","kind":"user","text":"\\u5931\\u8d25\\u8981\\u91CD\\u8bd5 \\u003cb\\u003e a\\/b \\ud83d\\ude80"}\n'), updated: 40 },
    { file: record({ id: "a", kind: "user", text: "重试 <b> a/b 🚀" }), updated: 30 },
  ];
  const plain = (items) => ({
    add(entry) {
      if (entry.boom) throw new Error("读不了");
      items.put(entry);
    },
  });
  const find = async (query) => (await search({ limit: 9, ms: 60000, query }, files, plain, () => ({ ref: {}, title: "" }))).sessions.map((one) => one.updated);
  for (const query of ["重试", "重试 <B>", "a/b", "🚀"]) assert.deepEqual(await find(query), [40, 30], query);
  assert.deepEqual(await find("u91cd"), []);
});

test("记录：从头一条条看、只看开头和末尾", async () => {
  const file = record(...[1, 2, 3, 4].map((id) => ({ id })));
  fs.appendFileSync(file, '{"id":5');
  const all = async (only) => {
    const ids = [];
    for await (const { id } of entries(file, only)) ids.push(id);
    return ids;
  };
  assert.deepEqual([await all(), await all((line) => line.includes("3"))], [[1, 2, 3, 4], [3]]);
  const ids = (...args) => peek(file, ...args).map((one) => one.id);
  // 一行 9 个字节：切断了的不要，没写完的也不要
  assert.deepEqual([ids(20), ids(20, { end: true }), ids(999, { only: (line) => line.includes("2") })], [[1, 2], [4], [2]]);
  assert.deepEqual(peek(`${file}.none`, 20), []);
});

test("会话那篇的例子：认对话、读记录、找字、问一句，盯着的文件变了会说", async () => {
  const [example] = [...fs.readFileSync(path.join(__dirname, "..", "docs", "session.md"), "utf8").matchAll(/^```js main\.js\r?\n([\s\S]*?)^```/gm)].map((found) => found[1]);
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-"));
  const source = example.replace('"./kuai.js"', JSON.stringify(SDK)).replace('"./jsonl.js"', JSON.stringify(JSONL));
  // 替身：把收到的参数和提示词原样说出来
  const bin = path.join(home, "bin");
  fs.mkdirSync(bin);
  const script = path.join(bin, "aide.js");
  fs.writeFileSync(script, `const said = require("node:fs").readFileSync(0, "utf8"); if (said === "login") { console.error("Not logged in"); process.exit(1); } console.log(process.argv.slice(2).join(" ") + " | " + said);`);
  if (process.platform === "win32") fs.writeFileSync(path.join(bin, "aide.cmd"), `@"${process.execPath}" "${script}" %*`);
  else fs.writeFileSync(path.join(bin, "aide"), `#!/bin/sh\nexec "${process.execPath}" "${script}" "$@"\n`, { mode: 0o755 });
  const one = stand(["-e", source], { env: { HOME: home, USERPROFILE: home, PATH: [bin, process.env.PATH].join(path.delimiter) } });
  await one.hello();
  const answer = await one.call("oneshot", { ctx: { cwd: home }, prompt: "写\n两行", model: "m1" });
  assert.equal(answer.result.text, "--print --no-session --no-tools --effort low --model m1 | 写\n两行");
  const deep = await one.call("oneshot", { ctx: { cwd: home }, prompt: "写", effort: "high" });
  assert.equal(deep.result.text, "--print --no-session --no-tools --effort high | 写");
  assert.equal((await one.call("oneshot", { ctx: { cwd: home }, prompt: "login" })).error.code, require(SDK).codes.LOGIN);
  const at = { session: "t1", run: 1, bind: 1, serve: 1 };
  assert.deepEqual((await one.call("session.open", { at, group: "session", started: Date.now() - 1000 })).result, {});
  assert.equal((await one.call("locate", { at })).result.state, "pending");
  assert.deepEqual((await one.call("records.read", { at, mode: "open" })).result.items, []);

  const file = path.join(home, ".aide", "c1.jsonl");
  fs.mkdirSync(path.dirname(file));
  fs.writeFileSync(file, jsonl([{ id: "u1", role: "user", text: "你好", time: 1 }]));
  const found = (await one.call("locate", { at })).result;
  assert.deepEqual([found.state, found.conversation, found.sure], ["bound", "c1", true]);
  const read = (await one.call("records.read", { at, mode: "open" })).result;
  assert.deepEqual([read.items.map((item) => item.kind), read.open_turn, read.watched], [["user"], true, true]);

  add(file, { id: "a1", role: "assistant", text: "你好！", time: 2 });
  assert.deepEqual((await one.next((message) => message.method === "records.dirty")).params, { at });
  const more = (await one.call("records.read", { at, mode: "tail", gen: read.gen, tail: read.tail })).result;
  assert.deepEqual([more.items.map((item) => item.text ?? item.kind), more.open_turn], [["你好！", "turn"], false]);

  // 休眠、归档的：照会话号找
  const ref = (conversation) => one.call("records.read", { ref: { conversation }, mode: "open" });
  assert.equal((await ref("c1")).result.items.length, 3);
  assert.equal((await ref("c2")).result.state, "gone");
  const { sessions } = (await one.call("sessions.search", { ctxs: [{ program: "aide-agent/aide" }], query: "你好！", limit: 5, ms: 900 })).result;
  assert.deepEqual(sessions.map(({ ref, hits }) => [ref, hits]), [[{ program: "aide-agent/aide", conversation: "c1" }, [{ item: "a1", role: "assistant", text: "你好！" }]]]);
  one.send({ method: "session.close", params: { at, group: "session" } });
  assert.equal((await one.call("locate", { at })).error.code, require(SDK).codes.STALE);
  assert.equal(await one.end(), 0);
});
