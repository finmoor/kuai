// 终端里跑的：Kuai 在伪终端里起它，它的输入输出就是用户的终端。
//
// 约定（plugins/docs/connect.md）：连上了才往屏幕上写；没连上的把原因写到标准错误、退出码不是 0。
"use strict";

const net = require("node:net");

const { Telnet } = require("./telnet.js");
const { CLOSED, Line, Login, decoder, encoder, why } = require("./text.js");

const values = JSON.parse(process.env.KUAI_TELNET);
// 里面有密码
delete process.env.KUAI_TELNET;
const en = values.lang === "en";
const say = (zh, english) => (en ? english : zh);

const { host, port, name, enter } = values;
const telnet = new Telnet({ term: values.term, user: values.user, size: [process.stdout.columns, process.stdout.rows] });
const decode = decoder(values.encoding);
const encode = encoder(values.encoding);
const login = new Login(values);
const line = new Line();

function leave(code, said) {
  if (said) process.stderr.write(`${said}\n`);
  if (process.stdin.isTTY) process.stdin.setRawMode(false);
  // 屏幕上的写完再走
  process.stdout.write("", () => process.exit(code));
}

let connected = false;
const socket = net.connect({ host, port, noDelay: true, keepAlive: true, keepAliveInitialDelay: 30000 });
const late = setTimeout(() => socket.destroy(Object.assign(new Error(), { code: "ETIMEDOUT" })), 15000);

const write = (bytes) => bytes.length > 0 && socket.write(bytes);

socket.on("connect", () => {
  clearTimeout(late);
  // 经跳板机的，连不到时是先连上、马上被关掉
  setTimeout(arrive, 1000);
  if (port === 23) write(telnet.hello());
  if (process.stdin.isTTY) process.stdin.setRawMode(true);
  process.stdin.on("data", typed);
  process.stdout.on("resize", () => write(telnet.resize([process.stdout.columns, process.stdout.rows])));
});

/** 连上了：对方说话了，或者过了一秒没关。 */
function arrive() {
  if (connected || socket.destroyed) return;
  connected = true;
  process.stdout.write(`${say("已连接", "Connected to")} ${name}\r\n`);
}

/** 没连上、断了。 */
function lost([zh, english]) {
  if (connected) leave(1, `${say("连接已断开：", "Disconnected: ")}${say(zh, english)}`);
  else leave(1, say(`无法连接 ${name}：${zh}`, `Could not connect to ${name}: ${english}`));
}

socket.on("data", (chunk) => {
  arrive();
  const { data, reply } = telnet.receive(chunk);
  write(reply);
  if (!data.length) return;
  const text = decode(data);
  process.stdout.write(text);
  const said = login.see(text);
  if (said) write(telnet.send(encode(`${said}\r`), enter));
});

socket.on("error", (err) => lost(why(err)));

socket.on("close", (failed) => failed || (connected ? leave(0) : lost(CLOSED)));

function typed(bytes) {
  login.stop();
  const text = bytes.toString("utf8");
  if (telnet.byChar) {
    if (!telnet.echoed) process.stdout.write(text.replaceAll("\r", "\r\n"));
    return write(telnet.send(encode(text), enter));
  }
  const { show, send } = line.type(text);
  process.stdout.write(show);
  if (send) write(telnet.send(encode(send), enter === "cr" ? "crlf" : enter));
}
