// 终端里跑的：Kuai 在伪终端里起它，它的输入输出就是用户的终端。
//
// 约定（plugins/docs/connect.md）：连上了才往屏幕上写；没连上的把原因写到标准错误、退出码不是 0。
"use strict";

const net = require("node:net");

const { Telnet } = require("./telnet.js");
const { Line, Login, decoder, encoder, why } = require("./text.js");

const values = JSON.parse(process.env.KUAI_TELNET);
// 里面有密码
delete process.env.KUAI_TELNET;
const en = values.lang === "en";
const say = (zh, english) => (en ? english : zh);

const { host, port, enter } = values;
const name = `${host.includes(":") ? `[${host}]` : host}:${port}`;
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
  connected = true;
  clearTimeout(late);
  process.stdout.write(`${say("已连接", "Connected to")} ${name}\r\n`);
  if (port === 23) write(telnet.hello());
  if (process.stdin.isTTY) process.stdin.setRawMode(true);
  process.stdin.on("data", typed);
  process.stdout.on("resize", () => write(telnet.resize([process.stdout.columns, process.stdout.rows])));
});

socket.on("data", (chunk) => {
  const { data, reply } = telnet.receive(chunk);
  write(reply);
  if (!data.length) return;
  const text = decode(data);
  process.stdout.write(text);
  const said = login.see(text);
  if (said) write(telnet.send(encode(`${said}\r`), enter));
});

socket.on("error", (err) => {
  const reason = why(err)[en ? 1 : 0];
  if (connected) leave(1, `${say("连接已断开：", "Disconnected: ")}${reason}`);
  else leave(1, say(`无法连接 ${name}：${reason}`, `Could not connect to ${name}: ${reason}`));
});

socket.on("close", () => connected && leave(0));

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
