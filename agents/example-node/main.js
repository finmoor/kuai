// 示例插件：标准输入输出上一行一条 JSON-RPC 2.0。日志写标准错误输出。
"use strict";

const readline = require("node:readline");

const PROTOCOL = 4;
const UNSUPPORTED = -32001;
const METHOD_NOT_FOUND = -32601;

function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}

// kuaid 问的：方法名 → 回答。抛出 { code, message } 就回错误。
const requests = {
  initialize() {
    // lanes：观察、动作两条道各能同时处理几个请求
    return { protocol: PROTOCOL, lanes: { watch: 4, act: 2 }, screen: { styles: false } };
  },

  // 一个终端里起了这家程序：at 是这次运行的身份，之后的请求都带着它
  "session.open"(params) {
    console.error(`session.open ${params.at.session} pid ${params.pid}`);
    return {};
  },

  // 这次运行连着哪个对话。认出来了回 state: "bound"、conversation（程序自己的会话号）、
  // records（记录在哪，自己定，之后原样带回来）
  locate() {
    return { state: "pending" };
  },

  // 一屏字 → 现在是哪种界面。params.screen.lines 是各行的文字
  view() {
    return { screen: "unknown", busy: "unknown", can_send: false };
  },
};

// kuaid 发的通知
const notifications = {
  ping(params) {
    send({ method: "pong", params: { n: params.n } });
  },
  "session.close"(params) {
    console.error(`session.close ${params.at.session}`);
  },
};

readline.createInterface({ input: process.stdin }).on("line", (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  const { id, method, params = {} } = message;
  if (id === undefined) {
    notifications[method]?.(params);
    return;
  }
  const handler = requests[method];
  if (!handler) {
    // 清单里没列的功能点 kuaid 不会来问；不认得的方法照协议回这个码
    send({ id, error: { code: METHOD_NOT_FOUND, message: `no such method: ${method}` } });
    return;
  }
  try {
    send({ id, result: handler(params) });
  } catch (err) {
    send({ id, error: { code: err.code ?? UNSUPPORTED, message: String(err.message ?? err) } });
  }
});
