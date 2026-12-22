// node --test plugins/extra/telnet/test.js
"use strict";

const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const net = require("node:net");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { Telnet } = require("./telnet.js");
const { Line, Login, decoder, encoder } = require("./text.js");

const [IAC, DONT, DO, WONT, WILL, SB, SE] = [255, 254, 253, 252, 251, 250, 240];

test("谈选项：要的跟着开，别的不要，一样的不再答", () => {
  const telnet = new Telnet();
  const said = (...bytes) => [...telnet.receive(Buffer.from(bytes)).reply];
  assert.deepEqual(said(IAC, WILL, 1), [IAC, DO, 1]);
  assert.deepEqual(said(IAC, WILL, 1), []);
  assert.ok(telnet.echoed && telnet.byChar);
  assert.deepEqual(said(IAC, WONT, 1), [IAC, DONT, 1]);
  assert.deepEqual(said(IAC, WILL, 42, IAC, DO, 34), [IAC, DONT, 42, IAC, WONT, 34]);
  assert.deepEqual(said(IAC, DO, 0), [IAC, WILL, 0]);
});

test("先提的，对方答应了不再答一遍", () => {
  const telnet = new Telnet({ size: [100, 255] });
  assert.deepEqual([...telnet.hello()], [IAC, WILL, 24, IAC, WILL, 31, IAC, DO, 3]);
  // 窗口大小里的 255 写两遍
  const { reply } = telnet.receive(Buffer.from([IAC, WILL, 3, IAC, DO, 24, IAC, DO, 31]));
  assert.deepEqual([...reply], [IAC, SB, 31, 0, 100, 0, 255, 255, IAC, SE]);
  assert.deepEqual([...telnet.resize([80, 24])], [IAC, SB, 31, 0, 80, 0, 24, IAC, SE]);
  assert.deepEqual([...new Telnet().resize([80, 24])], []);
});

test("终端类型一个一个报，用户名在环境里报", () => {
  const telnet = new Telnet({ term: "xterm-256color", user: "ops" });
  const name = () => {
    const { reply } = telnet.receive(Buffer.from([IAC, SB, 24, 1, IAC, SE]));
    return reply.subarray(4, -2).toString();
  };
  assert.deepEqual([name(), name(), name(), name()], ["XTERM-256COLOR", "XTERM", "VT100", "VT100"]);
  const { reply } = telnet.receive(Buffer.from([IAC, SB, 39, 1, IAC, SE]));
  assert.equal(reply.toString("latin1", 3, reply.length - 2), "\0\0USER\x01ops");
});

test("命令拆在两段里、数据里的 255、回车后面的 NUL", () => {
  const telnet = new Telnet();
  const got = [[65, IAC], [IAC, 66, 13, 0, 10], [IAC], [WILL], [3, 67]].map((part) => telnet.receive(Buffer.from(part)));
  assert.deepEqual([...Buffer.concat(got.map((one) => one.data))], [65, 255, 66, 13, 10, 67]);
  assert.deepEqual([...got[4].reply], [IAC, DO, 3]);
  assert.deepEqual([...telnet.send(Buffer.from([97, 255, 13]))], [97, 255, 255, 13, 0]);
  assert.deepEqual([...telnet.send(Buffer.from("\r"), "crlf")], [13, 10]);
  telnet.receive(Buffer.from([IAC, DO, 0]));
  assert.deepEqual([...telnet.send(Buffer.from("\r"))], [13]);
});

test("编码来回一样，拆开的字接得上", () => {
  for (const name of ["utf-8", "gbk", "big5", "shift_jis", "euc-kr"]) {
    const text = { "euc-kr": "한글 ok", shift_jis: "日本語 カナ" }[name] ?? "中文 ok";
    const bytes = encoder(name)(text);
    const decode = decoder(name);
    assert.equal([...bytes].map((byte) => decode(Buffer.from([byte]))).join(""), text, name);
  }
  assert.equal(encoder("gbk")("☃").toString(), "?");
});

test("自动登录：各答一次，密码不对不再试，用户敲了键就停", () => {
  const login = new Login({ user: "ops", password: "secret" });
  assert.equal(login.see("Welcome\r\nlogin: "), "ops");
  assert.equal(login.see("ops\r\nPass"), "");
  assert.equal(login.see("word: "), "secret");
  assert.equal(login.see("\r\nLogin incorrect\r\nlogin: "), "");
  const typed = new Login({ user: "ops" });
  typed.stop();
  assert.equal(typed.see("login: "), "");
  assert.equal(new Login({ user: "a" }).see("Last login: Mon\r\n"), "");
  assert.equal(new Login({ password: "p" }).see("密码："), "p");
});

test("对方不回显的攒成一行，能退格", () => {
  const line = new Line();
  assert.deepEqual(line.type("ab\x7fc中"), { show: "ab\b \bc中", send: "" });
  assert.deepEqual(line.type("\x7f\r"), { show: "\b\b  \b\b\r\n", send: "ac\r" });
  assert.deepEqual(line.type("\x03"), { show: "", send: "\x03" });
});

/** 起 client.js，回它写的和退出码。 */
function run(port, input) {
  const config = { host: "127.0.0.1", port, name: `127.0.0.1:${port}`, encoding: "gbk", term: "vt220", enter: "cr", user: "ops", password: "secret", lang: "zh-CN" };
  const child = spawn(process.execPath, [path.join(__dirname, "client.js")], {
    env: { ...process.env, KUAI_TELNET: JSON.stringify(config) },
  });
  let [out, err] = ["", ""];
  child.stdout.on("data", (chunk) => (out += chunk));
  child.stderr.on("data", (chunk) => (err += chunk));
  if (input) child.stdin.write(input);
  return new Promise((resolve) => child.on("close", (code) => resolve({ code, out, err })));
}

test("连上一个会问登录的：编码、登录都对，对方关了就退出", async () => {
  const got = [];
  const server = net.createServer((socket) => {
    socket.write(Buffer.from([IAC, WILL, 1, IAC, WILL, 3]));
    socket.write(Buffer.concat([encoder("gbk")("交换机\r\n"), Buffer.from("login: ")]));
    let asked = false;
    socket.on("data", (chunk) => {
      got.push(...chunk.filter((byte) => byte < 128 && byte > 3));
      const text = Buffer.from(got).toString();
      if (text.includes("ops\r") && !asked) {
        asked = true;
        socket.write("\r\nPassword: ");
      }
      if (text.includes("secret\r")) socket.end("\r\nok\r\n");
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const { code, out, err } = await run(port);
  server.close();
  assert.equal(code, 0, err);
  assert.match(out, new RegExp(`^已连接 127.0.0.1:${port}\r\n`));
  assert.match(out, /交换机[^]*ok/);
  assert.ok(!out.includes("secret"));
  // 没人听了：什么都不写，原因在标准错误
  const refused = await run(port);
  assert.deepEqual([refused.code, refused.out], [1, ""]);
  assert.match(refused.err, /无法连接 127\.0\.0\.1:\d+：连接被拒绝/);
});

test("测试连接回它先说的一句，马上断开的说出来；终端的命令里没有密码", async (t) => {
  let say = "\r\n\x1b[1m交换机 3F\x1b[0m\r\nlogin: ";
  const server = net.createServer((socket) => socket.on("error", () => {})[say ? "write" : "end"](say));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const { port } = server.address();
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello();
  const values = { host: " 127.0.0.1 ", port, password: "secret", encoding: "utf-8", term: "xterm", enter: "cr" };
  const ask = { connect: "telnet", values, address: "10.0.0.5:23", by: { lang: "zh-CN" } };
  assert.deepEqual((await one.call("connect.test", ask)).result, { message: "交换机 3F" });
  say = "";
  const { error } = await one.call("connect.test", ask);
  assert.deepEqual([error.message, error.data.en], ["无法连接 10.0.0.5:23：连接被对方关闭", "Could not connect to 10.0.0.5:23: Connection closed by the other side"]);
  const wrong = await one.call("connect.test", { ...ask, values: { ...values, port: 23.5 } });
  assert.equal(wrong.error.code, -32602);
  const { terminal } = (await one.call("connect.open", { key: "c1", view: "terminal", ...ask })).result;
  assert.ok(!terminal.argv.join(" ").includes("secret") && terminal.env.KUAI_TELNET.includes("secret"));
  assert.equal(await one.end(), 0);
});
