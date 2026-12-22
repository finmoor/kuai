// 示例插件：订阅发生的事、做一个通知渠道。标准输入输出上一行一条 JSON-RPC 2.0，日志写标准错误输出。
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");

const PROTOCOL = 4;
const METHOD_NOT_FOUND = -32601;
const INVALID_PARAMS = -32602;

// 握手时 kuaid 带来的设置（清单的 [[setting]]）；改了设置 kuaid 会重起这个进程
let settings = {};

function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}

// 问 kuaid（host.*）：发一个带编号的请求，回答来了再接着做
let nextId = 1;
const waiting = new Map();
function ask(method, params) {
  return new Promise((resolve, reject) => {
    const id = `p${nextId++}`;
    waiting.set(id, { resolve, reject });
    send({ id, method, params });
  });
}

function line(notice) {
  const prefix = settings.prefix ? `${settings.prefix} ` : "";
  return `${prefix}${new Date(notice.at).toISOString()} ${notice.kind} ${notice.title} ${notice.text ?? ""}\n`;
}

const requests = {
  initialize(params) {
    settings = params.settings ?? {};
    return { protocol: PROTOCOL, lanes: { watch: 4, act: 2 } };
  },

  // 订阅的几类里发生了的事，照先后。回了才算收到：没回的 kuaid 下次连同新的一起再发
  "events.push"(params) {
    const dir = process.env.KUAI_PLUGIN_DATA;
    if (dir) {
      fs.mkdirSync(dir, { recursive: true });
      const text = params.events.map((notice) => JSON.stringify(notice) + "\n").join("");
      fs.appendFileSync(path.join(dir, "events.jsonl"), text);
    }
    return {};
  },

  // 用户点了菜单里的命令：target 是点的那个对象（会话带名字、程序、目录；文件、仓库带路径）。
  // 回的都可以没有：message 一句话，url 让那一端打开，copy 让那一端复制
  "command.run"(params) {
    const target = params.target;
    if (params.command === "copy-dir") {
      return { message: `${target.name || target.session}：${target.path}`, copy: target.path };
    }
    // host.sessions：这台主机上现在的会话。处理函数可以回一个 Promise
    if (params.command === "sessions") {
      return ask("host.sessions", {}).then((got) => {
        const here = got.sessions.filter((one) => one.cwd === target.path);
        return { message: `${here.length}` };
      });
    }
    // host.notice：报一件事。kind 是清单里 [[notice]] 的编号，发给勾了这一类的通知渠道
    if (params.command === "announce") {
      return ask("host.notice", { kind: "announce", title: "example-events", text: target.name || target.session }).then(() => ({}));
    }
    if (params.command === "size") {
      return { message: `${fs.statSync(target.path).size} B` };
    }
    throw { code: METHOD_NOT_FOUND, message: "没有这条命令" };
  },

  // 把一段对话写成清单里声明的格式：meta 是标题、程序这些，items 是条目。name 不回就由 kuaid 起
  "export.render"(params) {
    if (params.format !== "json") throw { code: METHOD_NOT_FOUND, message: "没有这种格式" };
    return { text: JSON.stringify({ meta: params.meta, items: params.items }, null, 2) + "\n" };
  },

  // 经这个渠道发一件事：channel 是清单里渠道的编号，values 是这个去处填的。发不出去就报错，
  // kuaid 过一会儿再试两次
  "notify.send"(params) {
    if (params.channel !== "file") throw { code: METHOD_NOT_FOUND, message: "没有这个渠道" };
    const file = params.values.path;
    if (!file) throw { code: INVALID_PARAMS, message: "没填 path" };
    fs.appendFileSync(file, line(params.notice));
    return {};
  },
};

const notifications = {
  ping(params) {
    send({ method: "pong", params: { n: params.n } });
  },
};

const input = readline.createInterface({ input: process.stdin });
input.on("line", (text) => {
  let message;
  try {
    message = JSON.parse(text);
  } catch {
    return;
  }
  const { id, method, params = {} } = message;
  // 自己问 kuaid 的那些的回答
  if (method === undefined) {
    const asked = waiting.get(id);
    waiting.delete(id);
    if (message.error) asked?.reject(message.error);
    else asked?.resolve(message.result);
    return;
  }
  if (id === undefined) {
    notifications[method]?.(params);
    return;
  }
  const handler = requests[method];
  if (!handler) {
    send({ id, error: { code: METHOD_NOT_FOUND, message: `没有这个方法：${method}` } });
    return;
  }
  const failed = (err) => {
    const error = err && err.code ? err : { code: -32000, message: String(err && err.message ? err.message : err) };
    send({ id, error });
  };
  try {
    Promise.resolve(handler(params)).then((result) => send({ id, result }), failed);
  } catch (err) {
    failed(err);
  }
});
// kuaid 退出、停用这个插件时关掉标准输入：跟着退出
input.on("close", () => process.exit(0));
