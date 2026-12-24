// node --test plugins/extra/vnc/test.js
"use strict";

const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { serve } = require("./test-server.js");
const vnc = require("./vnc.js");

test("密码的算法：DES 的标准例子，密钥每个字节倒着排", () => {
  const password = Buffer.from([0x80, 0xc4, 0xa2, 0xe6, 0x91, 0xd5, 0xb3, 0xf7]).toString("latin1");
  assert.equal(vnc.answer(password, Buffer.from("Now is tNow is t")).toString("hex"), "3fa40e8a984d4815".repeat(2));
});

test("登录看看：三个版本，密码对不对、要不要，这里不会的方式", async () => {
  for (const version of [3, 7, 8]) {
    const server = await serve({ version, password: "secret", name: "桌面" });
    const to = { host: "127.0.0.1", port: server.port };
    assert.deepEqual(await vnc.test({ ...to, password: "secret" }), { version: `3.${version}`, name: "桌面", checked: true });
    await assert.rejects(vnc.test({ ...to, password: "x" }), (err) => err.login && (version < 8 || err.said === "password check failed!"));
    await assert.rejects(vnc.test(to), { needs: true });
    server.close();
  }
  const open = await serve({ version: 8, types: [30, 1] });
  assert.equal((await vnc.test({ host: "127.0.0.1", port: open.port })).name, "测试桌面");
  open.close();
  const other = await serve({ types: [5, 129] });
  assert.deepEqual(await vnc.test({ host: "127.0.0.1", port: other.port }), { version: "3.8", name: "", checked: false });
  other.close();
});

test("不是 VNC 的、没人听的、不说话的", async () => {
  const listen = async (say) => {
    const server = net.createServer(say);
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    return { port: server.address().port, close: () => server.close() };
  };
  const said = (port) => vnc.dial({ host: "127.0.0.1", port }).then(assert.fail, (err) => vnc.why(err)[0]);
  const ssh = await listen((socket) => socket.end("SSH-2.0-x\r\n"));
  assert.equal(await said(ssh.port), "该端口上不是 VNC 服务");
  const shy = await listen((socket) => socket.end());
  assert.equal(await said(shy.port), "服务器提前断开");
  ssh.close();
  shy.close();
  assert.equal(await said(ssh.port), "连接被拒绝");
});

const until = async (check) => {
  for (let i = 0; i < 200 && !check(); i += 1) await new Promise((resolve) => setTimeout(resolve, 25));
  assert.ok(check(), String(check));
};

test("打开：网页、noVNC 的文件拿得到，别的拿不到；连着画面，断了说得出为什么", async (t) => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-vnc-"));
  const one = stand([path.join(__dirname, "main.js")], { env: { KUAI_PLUGIN_DATA: data } });
  t.after(async () => {
    await one.end();
    fs.rmSync(data, { recursive: true, force: true });
  });
  const { call, send, next } = one;
  const state = async () => (await next(({ method }) => method === "connect.state")).params;
  await one.hello();
  const server = await serve({ password: "secret" });
  t.after(() => server.close());
  const values = { host: "127.0.0.1", port: server.port, user: "", password: "</script>", size: "scale" };
  const tested = await call("connect.test", { connect: "vnc", values: { ...values, password: "secret" }, by: { lang: "zh-CN" } });
  assert.deepEqual(tested.result, { message: "测试桌面 · RFB 3.8" });
  const ask = { key: "c1", connect: "vnc", values, view: "web", by: { lang: "zh-CN" } };
  const { web } = (await call("connect.open", ask)).result;
  const base = `http://127.0.0.1:${web.port}${web.path}`;

  const page = await (await fetch(base)).text();
  assert.match(page, /<html lang="zh-CN">/);
  // 填的里面有什么都关在那段 JSON 里
  const setup = JSON.parse(/<script type="application\/json" id="setup">(.*?)<\/script>/s.exec(page)[1]);
  assert.deepEqual(setup, { lang: "zh-CN", name: `127.0.0.1:${server.port}`, size: "scale", watch: false, login: { password: "</script>" } });
  // 引到的每个文件都在
  const seen = new Set();
  const walk = async (url) => {
    if (seen.has(url)) return;
    seen.add(url);
    const got = await fetch(url);
    assert.equal(got.status, 200, url);
    assert.match(got.headers.get("content-type"), /^text\/javascript/);
    const code = await got.text();
    for (const [, to] of code.matchAll(/^\s*(?:import|export|\}).*?["'](\.{1,2}\/[^"']+\.js)["'];?$/gm)) await walk(new URL(to, url).href);
  };
  await walk(`${base}page.js`);
  assert.ok(seen.size > 30, `${seen.size}`);
  for (const wrong of ["main.js", "..%2fmain.js", "..%5cmain.js", "novnc/README.md", "none.js"]) {
    assert.equal((await fetch(base + wrong)).status, 404, wrong);
  }

  // 公钥：没见过、信任、换了
  const post = async (what, body) => (await fetch(base + what, { method: "POST", body })).json();
  const print = (body) => crypto.createHash("sha256").update(body).digest("hex").toUpperCase().match(/../g).join(":");
  assert.deepEqual(await post("key", "one"), { fingerprint: print("one"), known: false, changed: false });
  await post("trust", "one");
  assert.deepEqual(await post("key", "one"), { fingerprint: print("one"), known: true, changed: false });
  assert.deepEqual(await post("key", "two"), { fingerprint: print("two"), known: false, changed: true });
  // 记着公钥的文件读不了：说出原因，不当成没见过的，也不为它退出
  const kept = path.join(data, "servers.json");
  const text = fs.readFileSync(kept);
  fs.rmSync(kept);
  fs.mkdirSync(kept);
  const unread = await fetch(`${base}key`, { method: "POST", body: "one" });
  assert.equal(unread.status, 500);
  assert.notEqual(await unread.text(), "");
  fs.rmdirSync(kept);
  fs.writeFileSync(kept, text);
  assert.equal((await post("key", "one")).known, true);

  if (!globalThis.WebSocket) return;
  const connect = () => {
    const ws = new WebSocket(`${base.replace("http", "ws")}ws`);
    ws.binaryType = "arraybuffer";
    ws.got = Buffer.alloc(0);
    ws.onmessage = ({ data }) => (ws.got = Buffer.concat([ws.got, Buffer.from(data)]));
    return ws;
  };
  const ws = connect();
  await until(() => ws.got.length === 12);
  assert.equal(ws.got.toString(), "RFB 003.008\n");
  ws.send("RFB 003.008\n");
  await until(() => ws.got.length === 14);
  ws.send(new Uint8Array([2]));
  await until(() => ws.got.length === 30);
  assert.deepEqual(await state(), { key: "c1", state: "up", text: "" });
  // 服务器那头断了：网页这头也断，状态推出去
  server.cut();
  await until(() => ws.readyState === WebSocket.CLOSED);
  assert.equal((await state()).state, "down");
  // 再连是新的一条；服务器没了的说原因
  const again = connect();
  await until(() => again.got.length === 12);
  assert.equal((await state()).state, "up");
  again.close();
  await until(() => again.readyState === WebSocket.CLOSED);
  server.close();
  const failed = connect();
  await until(() => failed.readyState === WebSocket.CLOSED);
  assert.equal(await (await fetch(`${base}reason`)).text(), "连接被拒绝");
  // 只有没连上的这一条：自己关的不算断
  assert.deepEqual(one.left("connect.state").map(({ params }) => params.state), ["down"]);

  send({ method: "connect.close", params: { key: "c1" } });
  let gone = false;
  await until(() => (fetch(base).catch(() => (gone = true)), gone));
  const refused = await call("connect.open", { ...ask, key: "c2" });
  assert.equal(refused.error.message, `无法连接 127.0.0.1:${server.port}：连接被拒绝`);
  // 插件重起过的照样给网页，由它自己重连
  assert.ok((await call("connect.open", { ...ask, key: "c2", again: true })).result.web.port);
});
