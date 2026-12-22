// Telnet：终端里跑的是 client.js，这里只说怎么起它、试一试连不连得上。
"use strict";

const net = require("node:net");
const path = require("node:path");

const { codes, fail, serve } = require("./kuai.js");
const { Telnet } = require("./telnet.js");
const { CLOSED, decoder, why } = require("./text.js");

/** 要连的：地址去掉空白，端口查一下。`name` 是说给人看的：经跳板机时 `host` 是本机。 */
function target({ host, port }, address) {
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw fail("端口须为 1～65535 的整数", { code: codes.BAD_PARAMS, en: "The port must be a whole number from 1 to 65535" });
  }
  const bare = host.trim().replace(/^\[|\]$/g, "");
  return { host: bare, port, name: address || `${bare.includes(":") ? `[${bare}]` : bare}:${port}` };
}

function open({ values, address, by }) {
  const config = { ...values, ...target(values, address), lang: by.lang };
  return {
    terminal: {
      argv: [process.execPath, path.join(__dirname, "client.js")],
      env: { KUAI_TELNET: JSON.stringify(config) },
    },
  };
}

/** 连上，等它先说一句（登录提示、设备的名字）。 */
function test({ values, address }, { signal }) {
  const { host, port, name } = target(values, address);
  return new Promise((resolve, reject) => {
    const telnet = new Telnet({ term: values.term });
    const decode = decoder(values.encoding);
    let text = "";
    const socket = net.connect({ host, port, signal });
    const refuse = ([zh, en]) => fail(`无法连接 ${name}：${zh}`, { en: `Could not connect to ${name}: ${en}` });
    const finish = () => {
      socket.destroy();
      const first = text.split(/[\r\n]+/).map((one) => one.trim()).find(Boolean);
      // eslint-disable-next-line no-control-regex
      const said = first?.replace(/\x1b\[[0-9;?]*[a-z]|[\x00-\x1f]/gi, "").slice(0, 80);
      resolve({ message: said ?? "" });
    };
    const late = setTimeout(() => socket.destroy(Object.assign(new Error(), { code: "ETIMEDOUT" })), 15000);
    socket.on("connect", () => {
      clearTimeout(late);
      if (port === 23) socket.write(telnet.hello());
      setTimeout(finish, 1200);
    });
    socket.on("data", (chunk) => {
      const { data, reply } = telnet.receive(chunk);
      if (reply.length) socket.write(reply);
      text += decode(data);
    });
    socket.on("error", (err) => {
      clearTimeout(late);
      reject(signal.aborted ? err : refuse(why(err)));
    });
    // 一句没说就断了
    socket.on("close", () => text || reject(refuse(CLOSED)));
  });
}

serve({ "connect.open": open, "connect.test": test });
