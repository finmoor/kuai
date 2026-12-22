// node --test plugins/sdk/test.js
"use strict";

const assert = require("node:assert/strict");
const childProcess = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const SDK = path.join(__dirname, "kuai.js");

/** 起一个用 SDK 写的插件（`source` 是它的代码），站在 kuaid 那一头和它说话。 */
function plugin(source, env = {}) {
  const child = childProcess.spawn(process.execPath, ["-e", `const kuai = require(${JSON.stringify(SDK)});\n${source}`], {
    env: { ...process.env, ...env },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const got = [];
  const waiters = [];
  let rest = "";
  let errors = "";
  child.stderr.setEncoding("utf8").on("data", (text) => (errors += text));
  child.stdout.setEncoding("utf8").on("data", (text) => {
    const lines = (rest + text).split("\n");
    rest = lines.pop();
    for (const line of lines) {
      const message = JSON.parse(line);
      const at = waiters.findIndex((one) => one.wants(message));
      if (at >= 0) waiters.splice(at, 1)[0].resolve(message);
      else got.push(message);
    }
  });
  const next = (wants) =>
    new Promise((resolve) => {
      const at = got.findIndex(wants);
      if (at >= 0) resolve(got.splice(at, 1)[0]);
      else waiters.push({ wants, resolve });
    });
  const write = (bytes) => child.stdin.write(bytes);
  const send = (message) => write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  let id = 0;
  return {
    child,
    write,
    send,
    next,
    errors: () => errors,
    closed: new Promise((resolve) => child.on("close", (code) => resolve(code))),
    call(method, params) {
      const mine = ++id;
      send({ id: mine, method, params });
      return next((message) => message.id === mine && !message.method);
    },
  };
}

const HELLO = { protocol: 4, kuaid: "0.0.0", os: "linux" };

test("握手、心跳、关了标准输入就退出", async () => {
  const one = plugin(`
    kuai.serve(
      { "command.run": () => ({ message: kuai.settings.word }) },
      { start: (init) => kuai.log("起来了", init.kuaid), lanes: { watch: 1 } },
    );
    setInterval(() => {}, 1000);`);
  const hello = await one.call("initialize", { ...HELLO, settings: { word: "好" } });
  assert.deepEqual(hello.result, { protocol: 4, lanes: { watch: 1 } });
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
      system: () => require("node:fs").readFileSync("/no/such/file"),
      fetched: () => fetch("data:,x", { signal: AbortSignal.abort() }),
      nothing: () => {},
      circular: () => { const it = {}; it.it = it; return it; },
    });`);
  await one.call("initialize", HELLO);
  assert.deepEqual((await one.call("known")).error, { code: -32009, message: "文件已损坏", data: { en: "The file is damaged" } });
  assert.deepEqual((await one.call("plain")).error, { code: -32000, message: "不行" });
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
      slow: () => kuai.ask("host.none", {}, 30),
      tell: () => { kuai.fired("k1", "GET /"); kuai.dirty({ session: "t1" }); },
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

  assert.equal((await one.call("slow")).error.code, -32003);
  await one.call("tell");
  assert.deepEqual((await one.next((message) => message.method === "trigger.fired")).params, { key: "k1", summary: "GET /" });
  assert.deepEqual((await one.next((message) => message.method === "records.dirty")).params, { at: { session: "t1" } });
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
  const code = (file) => [...fs.readFileSync(path.join(docs, file), "utf8").matchAll(/^```js\r?\n([\s\S]*?)^```/gm)].map((found) => found[1]);
  for (const block of fs.readdirSync(docs).flatMap(code)) new vm.Script(`(async () => {${block}\n})`);

  const about = fs.readFileSync(path.join(docs, "protocol.md"), "utf8");
  for (const name of Object.keys(require(SDK))) assert.match(about, new RegExp(`\\b${name}\\b`), `没写 ${name}`);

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

test("数据目录：存下读得回，读不了的是给的那个", async () => {
  const data = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-sdk-")), "data");
  const one = plugin(
    `kuai.serve({
      put: ({ value }) => kuai.save("a.json", value),
      get: () => ({ value: kuai.load("a.json", null), none: kuai.load("b.json", []), dir: kuai.dataDir() }),
    });`,
    { KUAI_PLUGIN_DATA: data },
  );
  await one.call("initialize", HELLO);
  await one.call("put", { value: { n: 1 } });
  await one.call("put", { value: { n: 2 } });
  assert.deepEqual((await one.call("get")).result, { value: { n: 2 }, none: [], dir: data });
  assert.deepEqual(fs.readdirSync(data), ["a.json"]);
  one.child.stdin.end();
  await one.closed;
  fs.rmSync(path.dirname(data), { recursive: true });
});
