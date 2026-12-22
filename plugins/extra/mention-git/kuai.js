// 写 Kuai 插件用的 SDK：一个文件，Node.js 18 以上，不依赖别的包。
//
// 插件装上去是整个目录拷走，所以每个插件目录里各放一份，不要改（源文件是 Kuai 仓库的 plugins/sdk/kuai.js）。
// 写法见 plugins/README.md，各条消息带什么见 plugins/docs/。
//
//   const kuai = require("./kuai.js");
//   kuai.serve({
//     "command.run": ({ target }) => ({ message: target.path }),
//   });
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

/** 协议号：和 kuaid 的不一样就起不来。 */
const PROTOCOL = 4;

/** 错误码：`throw fail("文件已损坏", { code: codes.BROKEN })`。 */
const codes = {
  /** 没有这个方法 */
  NO_METHOD: -32601,
  /** 参数不对 */
  BAD_PARAMS: -32602,
  /** 别的错，不写就是它 */
  OTHER: -32000,
  /** 这个版本、这种情形不支持 */
  UNSUPPORTED: -32001,
  /** 程序的画面、回答不是预期的样子 */
  UNEXPECTED: -32002,
  /** 没等到 */
  TIMEOUT: -32003,
  /** 没登录 */
  LOGIN: -32004,
  /** 请求里的 `at` 过期了 */
  STALE: -32005,
  /** 正忙 */
  BUSY: -32006,
  /** 取消了 */
  CANCELLED: -32007,
  /** 文件坏了，或不是说的那种格式 */
  BROKEN: -32009,
  /** 文件太大 */
  TOO_BIG: -32010,
  /** 文件加了密 */
  LOCKED: -32011,
  /** 要的那一样不存在 */
  MISSING: -32012,
  /** 没有权限 */
  DENIED: -32013,
  /** 已经有了 */
  EXISTS: -32014,
};

/** 设置里现在填的（清单的 `[[setting]]`）：握手时填好，改了设置 kuaid 会重起插件。 */
const settings = {};
/** 问出去、等着回答的：编号 → {resolve, reject, timer} */
const waiting = new Map();
let asked = 0;
/** 正在做的：kuaid 的请求的编号 → 停手用的 AbortController */
const working = new Map();

/** 给人看的错。别的错（系统的、`fetch` 的）也可能有 `code`，和这里的码不是一回事，所以单分一类。 */
class Failure extends Error {}

/** 一个给人看的错：`code` 见 `codes`，`en` 是英文的说法。 */
function fail(message, { code = codes.OTHER, en } = {}) {
  return Object.assign(new Failure(message), { code, ...(en ? { en } : {}) });
}

/** 写一行日志：进 kuaid 的日志，开发模式下 `kuai plugin log` 也看得到。 */
function log(...parts) {
  console.error(...parts);
}

function send(message) {
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
}

/** 给 kuaid 发一条通知，不等回答。 */
function notify(method, params = {}) {
  send({ method, params });
}

/** 问 kuaid 一件事，最多等 `ms` 毫秒；0 是一直等。 */
function ask(method, params = {}, ms = 10000) {
  return new Promise((resolve, reject) => {
    const id = ++asked;
    const late = () => {
      waiting.delete(id);
      reject(fail("Kuai 没有回答", { code: codes.TIMEOUT, en: "No answer from Kuai" }));
    };
    const timer = ms ? setTimeout(late, ms) : undefined;
    waiting.set(id, { resolve, reject, timer });
    send({ id, method, params });
  });
}

/** 这台主机上现在的会话：`[{id, name, cwd, program, status}]`。 */
async function sessions() {
  return (await ask("host.sessions")).sessions;
}

/** 报一件事：`{kind, title, text, title_en, text_en}`，`kind` 是清单里 `[[notice]]` 的编号。 */
function notice(what) {
  return ask("host.notice", what);
}

/**
 * 做到一半问用户：弹一个框，等他填好，回各格的值。`by` 是请求里带着的那个；`what` 是
 * `{title, text, fields, errors, confirm}`，`fields` 和清单里的字段一个写法，不写就是问他确不确定。他取消了、
 * 没人在场时抛 `CANCELLED`，不接就是这个请求也取消了。
 */
async function askUser(by, what) {
  return (await ask("host.ask", { ...what, ask: by?.ask ?? "" }, 0)).values;
}

/** 做到哪了，显示给用户：`{text, done, total}`，都可以不写。`by` 是请求里带着的那个。 */
function progress(by, what) {
  if (by?.ask) notify("host.progress", { ...what, ask: by.ask });
}

/** 插件自己的密码、令牌，存在系统的密钥库里：`get` 没存过的是 null。 */
const keep = {
  get: async (id) => (await ask("host.keep.get", { id })).value,
  set: (id, value) => ask("host.keep.set", { id, value }),
  delete: (id) => ask("host.keep.delete", { id }),
};

/**
 * 在本机开一个网页，给能放网页的功能点用（回答里的 `web`）。`handler(req, res)` 同 `node:http` 的，
 * `req.url` 已经去掉地址里随机的那段，是 `/`、`/app.js?v=1`；`socket(req, socket, head)` 收 WebSocket 的
 * 握手。只听 127.0.0.1，不带那一段的一律拒绝。回 `{web, close}`：`web` 原样放进回答，不用了调 `close()`。
 */
async function webPage(handler, { height, socket } = {}) {
  const key = `/${require("node:crypto").randomBytes(24).toString("hex")}`;
  const ours = (req) => {
    if (!req.url.startsWith(`${key}/`)) return false;
    req.url = req.url.slice(key.length);
    return true;
  };
  const server = require("node:http").createServer((req, res) => {
    if (ours(req)) handler(req, res);
    else res.writeHead(403).end();
  });
  const sockets = new Set();
  server.on("connection", (one) => {
    sockets.add(one);
    one.on("close", () => sockets.delete(one));
  });
  server.on("upgrade", (req, one, head) => {
    if (socket && ours(req)) socket(req, one, head);
    else one.destroy();
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  return {
    web: { port: server.address().port, path: `${key}/`, height },
    close() {
      server.close();
      for (const one of sockets) one.destroy();
    },
  };
}

/** 触发器该运行了：`key` 是 `trigger.watch` 给的，`summary` 写进运行记录。 */
function fired(key, summary = "") {
  notify("trigger.fired", { key, summary });
}

/** 这个会话的记录变了，请 kuaid 来读。 */
function dirty(at) {
  notify("records.dirty", { at });
}

/** 放数据的目录，更新插件时留着。装着插件的那个目录不要写：文件变了要重新确认。 */
function dataDir() {
  const dir = process.env.KUAI_PLUGIN_DATA || path.join(os.tmpdir(), `kuai-plugin-${path.basename(__dirname)}`);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

/** 读数据目录里的一个 JSON 文件；没有、读不了是 `fallback`。 */
function load(name, fallback) {
  try {
    return JSON.parse(fs.readFileSync(path.join(dataDir(), name), "utf8"));
  } catch {
    return fallback;
  }
}

/** 存成数据目录里的一个 JSON 文件。先写到旁边再换上去：写到一半被结束，原来的还在。 */
function save(name, value) {
  const file = path.join(dataDir(), name);
  const next = `${file}.new`;
  fs.writeFileSync(next, JSON.stringify(value), { mode: 0o600 });
  fs.renameSync(next, file);
}

/** 错误写成协议的样子。不是 `fail` 出来的把堆栈写进日志。 */
function errorOf(method, err) {
  if (err instanceof Failure) {
    return { code: err.code, message: err.message, ...(err.en ? { data: { en: err.en } } : {}) };
  }
  log(`${method}: ${err?.stack ?? err}`);
  return { code: codes.OTHER, message: String(err?.message ?? err) };
}

/**
 * 在标准输入输出上服务。
 *
 * - `methods`：方法名 → `(params, { signal }) => 回答`，可以是 async；没东西可回就不回。做不成抛
 *   `fail(…)`。`signal` 是 AbortSignal：kuaid 不等了（取消、超时）就触发，做得久的看着它停手。
 * - `start`：握手前先做的（连上什么、起本机的服务），做完才算起来；抛错就是起不来，原因写进日志。
 * - `on`：kuaid 发的通知，方法名 → `(params) => {}`。
 * - `lanes`：能同时处理几个请求，多的 kuaid 排着。默认 `{ watch: 4, act: 4 }`，`act` 是做得久的那几种（见
 *   docs/protocol.md）；一次只做一件的写 1。
 */
function serve(methods, { start, on = {}, lanes } = {}) {
  // 标准输出是协议用的：顺手写的 console.log 改到日志里
  console.log = console.info = console.debug = console.error;

  const initialize = async (params) => {
    Object.assign(settings, params.settings);
    await start?.(params);
    return { protocol: PROTOCOL, ...(lanes ? { lanes } : {}) };
  };

  const answer = async (id, method, params) => {
    const stop = new AbortController();
    working.set(id, stop);
    try {
      const work = method === "initialize" ? initialize : Object.hasOwn(methods, method) ? methods[method] : null;
      if (!work) throw fail(`没有这个方法：${method}`, { code: codes.NO_METHOD, en: `No such method: ${method}` });
      send({ id, result: (await work(params, { signal: stop.signal })) ?? {} });
    } catch (err) {
      // 停手时抛的（AbortError）不是毛病，不记日志
      const cancelled = stop.signal.aborted && !(err instanceof Failure);
      send({ id, error: cancelled ? { code: codes.CANCELLED, message: "已取消", data: { en: "Canceled" } } : errorOf(method, err) });
    } finally {
      working.delete(id);
    }
  };

  const noted = async (method, params) => {
    if (method === "ping") return notify("pong", { n: params.n });
    if (method === "cancel") return working.get(params.id)?.abort();
    if (!Object.hasOwn(on, method)) return;
    try {
      await on[method](params);
    } catch (err) {
      errorOf(method, err);
    }
  };

  const receive = (line) => {
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const { id, method, params, result, error } = message ?? {};
    if (method !== undefined) {
      if (id === undefined || id === null) void noted(method, params ?? {});
      else void answer(id, method, params ?? {});
      return;
    }
    const found = waiting.get(id);
    if (!found) return;
    waiting.delete(id);
    clearTimeout(found.timer);
    if (error) found.reject(fail(error.message, { code: error.code, en: error.data?.en }));
    else found.resolve(result ?? {});
  };

  // 自己照 \n 断行：node:readline 遇到 U+2028、U+2029 也断，正文里带着它们的消息会断成两截
  let rest = [];
  process.stdin.on("data", (chunk) => {
    let from = 0;
    for (let to = chunk.indexOf(10); to >= 0; to = chunk.indexOf(10, from)) {
      rest.push(chunk.subarray(from, to));
      from = to + 1;
      const line = Buffer.concat(rest).toString("utf8");
      rest = [];
      receive(line);
    }
    if (from < chunk.length) rest.push(chunk.subarray(from));
  });
  // kuaid 关了标准输入就是让它退出：不自己退的话开着的定时器、端口会一直留着它
  for (const [stream, event] of [[process.stdin, "end"], [process.stdin, "error"], [process.stdout, "error"]]) {
    stream.on(event, () => process.exit(0));
  }
}

module.exports = {
  PROTOCOL,
  ask,
  askUser,
  codes,
  dataDir,
  dirty,
  fail,
  fired,
  keep,
  load,
  log,
  notice,
  notify,
  progress,
  save,
  serve,
  sessions,
  settings,
  webPage,
};
