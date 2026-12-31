// 写 Kuai 插件用的 SDK：一个文件，Node.js 18 以上，不依赖别的包。
// Copyright (c) 2026 Finn，MIT 许可（SPDX-License-Identifier: MIT），全文在 Kuai 仓库的 plugins/sdk/LICENSE。
//
// 插件装上去是整个目录拷走，所以每个插件目录里各放一份，不要改（源文件是 Kuai 仓库的 plugins/sdk/kuai.js）。
// 写法见 plugins/README.md，各条消息带什么见 plugins/docs/。
//
//   const kuai = require("./kuai.js");
//   kuai.serve({
//     "command.run": ({ target }) => ({ message: target.path }),
//   });
"use strict";

const { spawn, spawnSync } = require("node:child_process");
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
  /** 到了用量上限 */
  LIMIT: -32015,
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

/** 一个给人看的错：`code` 见 `codes`，`en` 是英文的说法；限流了的写 `retry`，多少毫秒以后再来。 */
function fail(message, { code = codes.OTHER, en, retry } = {}) {
  return Object.assign(new Failure(message), { code, ...(en ? { en } : {}), ...(retry === undefined ? {} : { retry }) });
}

/** 写一行日志：`kuai plugin log` 看得到，也进 kuaid 的日志。 */
function log(...parts) {
  console.error(...parts);
}

/** 写成一行。切断了的表情（半个代理对）不是合法的 JSON 文字，整条都会作废：换成 U+FFFD。 */
function encode(message) {
  const text = JSON.stringify(message);
  // 成对的原样写，写成 `\ud83d` 的只有半个的
  return text.includes("\\ud") ? text.replace(/\\(ud[89a-f][0-9a-f]{2}|[^])/g, (all, what) => (what.length > 1 ? "\\ufffd" : all)) : text;
}

function send(message) {
  process.stdout.write(`${encode({ jsonrpc: "2.0", ...message })}\n`);
}

/** 给 kuaid 发一条通知，不等回答。 */
function notify(method, params = {}) {
  send({ method, params });
}

/** 问 kuaid 一件事，最多等 `ms` 毫秒；0 是一直等。 */
function ask(method, params = {}, ms = 10000) {
  if (typeof method !== "string") throw new TypeError("ask(方法, 参数)：第一个是方法名；问用户的是 askUser(by, …)");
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

/**
 * 报一件事：`{kind, title, text, title_en, text_en}`，`kind` 是清单里 `[[notice]]` 的编号。回有没有人收：没有
 * 渠道勾这一类的是 false，别记成报过了。
 */
async function notice(what) {
  return (await ask("host.notice", what)).heard === true;
}

/**
 * 项目记忆，清单里要写 `[grant] memory = "read"` 或 `"write"`。`dir` 是项目里的一个目录，那个项目没开记忆时抛 `MISSING`。
 * `save` 改已有的要带读到的 `rev`，不对时抛 `STALE`。
 */
const memory = {
  projects: async () => (await ask("host.memory.projects")).projects,
  search: async (dir, query = "") => (await ask("host.memory.search", { dir, query })).notes,
  read: (dir, name) => ask("host.memory.read", { dir, name }),
  /** `note`：`{name, about, kind, text, quote, rev}` */
  save: (dir, note) => ask("host.memory.save", { ...note, dir }),
  archive: (dir, name, rev) => ask("host.memory.archive", { dir, name, rev }),
};

/**
 * 做到一半问用户：弹一个框，等他填好，回各格的值。`by` 是请求里带着的那个；`what` 是
 * `{title, text, fields, values, errors, confirm}`，`fields` 和清单里的字段一个写法，不写就是问他确不确定；
 * `values` 是先填上的。他取消了、没人在场时抛 `CANCELLED`，不接就是这个请求也取消了。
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

/** 浏览器和 `fetch` 不肯连的端口（WHATWG Fetch 标准的 port blocking），自己开的网页落在上面就打不开。 */
const BLOCKED = new Set([
  1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179,
  389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000,
  6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
]);

/**
 * 同全局的 `fetch`，另外哪个端口都连：自己架的服务常开在 10080、6666 这样的端口上，`fetch` 照浏览器的规矩不连，报
 * `bad port`。
 */
async function fetchAny(url, init = {}, hops = 20) {
  const at = new URL(url);
  // 写全：插件自己的 `const { fetch } = …` 在 `node -e` 里会盖住全局的那个
  if (!BLOCKED.has(Number(at.port))) return globalThis.fetch(url, init);
  const { redirect = "follow", signal } = init;
  const asked = new Request(at, init);
  const body = asked.body ? Buffer.from(await asked.arrayBuffer()) : undefined;
  const { request } = require(at.protocol === "https:" ? "node:https" : "node:http");
  const reply = await new Promise((resolve, reject) => {
    const failed = (err) => reject(signal?.aborted ? signal.reason : new TypeError("fetch failed", { cause: err }));
    request(at, { method: asked.method, headers: Object.fromEntries(asked.headers), signal }, resolve).on("error", failed).end(body);
  });
  const { statusCode: status, statusMessage: statusText, rawHeaders } = reply;
  const to = redirect !== "manual" && status >= 300 && status < 400 && reply.headers.location;
  const empty = to || asked.method === "HEAD" || [204, 205, 304].includes(status);
  if (empty) reply.on("error", () => {}).resume();
  if (to) {
    if (hops === 0) throw new TypeError("fetch failed", { cause: new Error("redirect count exceeded") });
    // 规矩同 `fetch`：去别的网站不带口令；303，和 POST 遇到 301、302 的，变成 GET
    const next = new URL(to, at);
    const headers = new Headers(asked.headers);
    if (next.origin !== at.origin) ["authorization", "cookie"].forEach((name) => headers.delete(name));
    const plain = status === 303 || (status < 303 && asked.method === "POST");
    if (plain) headers.delete("content-type");
    const same = plain ? { method: "GET", body: undefined } : { method: asked.method, body };
    return fetchAny(next, { ...init, headers, ...same }, hops - 1);
  }
  const headers = rawHeaders.flatMap((name, i) => (i % 2 ? [] : [[name, rawHeaders[i + 1]]]));
  const read = empty ? null : require("node:stream").Readable.toWeb(reply);
  // 读到一半取消的，报的是取消的原因
  return new Response(read && signal ? read.pipeThrough(new TransformStream(), { signal }) : read, { status, statusText, headers });
}

/**
 * 在本机开一个网页，给能放网页的功能点用（回答里的 `web`）。`handler(req, res)` 同 `node:http` 的，
 * `req.url` 已经去掉地址里随机的那段，是 `/`、`/app.js?v=1`；`socket(req, socket, head)` 收 WebSocket 的
 * 握手。抛了错的写进日志，回 500。只听 127.0.0.1，不带那一段的一律拒绝。回 `{web, close}`：`web` 原样放进
 * 回答，不用了调 `close()`。
 */
async function webPage(handler, { height, socket } = {}) {
  const key = `/${require("node:crypto").randomBytes(24).toString("hex")}`;
  const ours = (req) => {
    if (!req.url.startsWith(`${key}/`)) return false;
    req.url = req.url.slice(key.length);
    return true;
  };
  // 没人接的错会让整个插件退出，别的网页、正在做的事一起断
  const safely = async (work, broken) => {
    try {
      await work();
    } catch (err) {
      log(`网页：${err?.stack ?? err}`);
      broken();
    }
  };
  const server = require("node:http").createServer((req, res) => {
    if (!ours(req)) return res.writeHead(403).end();
    return safely(() => handler(req, res), () => (res.headersSent ? res.destroy() : res.writeHead(500).end()));
  });
  const sockets = new Set();
  server.on("connection", (one) => {
    sockets.add(one);
    one.on("close", () => sockets.delete(one)).on("error", () => one.destroy());
  });
  server.on("upgrade", (req, one, head) => {
    if (!socket || !ours(req)) return one.destroy();
    return safely(() => socket(req, one, head), () => one.destroy());
  });
  const listen = () => new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  await listen();
  while (BLOCKED.has(server.address().port)) {
    await new Promise((resolve) => server.close(resolve));
    await listen();
  }
  return {
    web: { port: server.address().port, path: `${key}/`, height },
    close() {
      server.close();
      for (const one of sockets) one.destroy();
    },
  };
}

/** 一条 WebSocket 消息最长这么多字节 */
const MESSAGE = 64 << 20;

/**
 * 接下一个 WebSocket，在 `webPage` 的 `socket` 里用。回一个双工流：读到的一块是一条消息，文字的是字符串，
 * 别的是 Buffer；写字符串发文字，写 Buffer 发二进制；能 `pipe`，会等对方收。断了是 `close`，不报 `error`。
 * 不是 WebSocket 的握手已经拒绝，回 null。
 */
function webSocket(req, socket, head) {
  const { Duplex } = require("node:stream");
  const key = req.headers["sec-websocket-key"];
  socket.on("error", () => {});
  if (!key || req.headers["sec-websocket-version"] !== "13") {
    socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
    return null;
  }
  const hash = require("node:crypto").createHash("sha1").update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`);
  const lines = ["HTTP/1.1 101 Switching Protocols", "Upgrade: websocket", "Connection: Upgrade"];
  lines.push(`Sec-WebSocket-Accept: ${hash.digest("base64")}`);
  const spoken = req.headers["sec-websocket-protocol"]?.split(",")[0].trim();
  if (spoken) lines.push(`Sec-WebSocket-Protocol: ${spoken}`);
  socket.setNoDelay(true);
  socket.write(`${lines.join("\r\n")}\r\n\r\n`);

  const frame = (kind, body, done) => {
    const size = body.length;
    const lead = Buffer.alloc(size < 126 ? 2 : size < 65536 ? 4 : 10);
    lead[0] = 0x80 | kind;
    lead[1] = size < 126 ? size : size < 65536 ? 126 : 127;
    if (lead.length === 4) lead.writeUInt16BE(size, 2);
    if (lead.length === 10) lead.writeBigUInt64BE(BigInt(size), 2);
    socket.cork();
    socket.write(lead);
    socket.write(body, done && (() => done()));
    socket.uncork();
  };
  let over = false;
  const shut = () => {
    if (over) return;
    over = true;
    frame(8, Buffer.from([1000 >> 8, 1000 & 255]));
    socket.end();
  };
  const stream = new Duplex({
    readableObjectMode: true,
    decodeStrings: false,
    read: () => socket.resume(),
    // 对方已经走了，还在写的不管
    write: (chunk, _, done) => (over ? done() : frame(typeof chunk === "string" ? 1 : 2, Buffer.from(chunk), done)),
    final: (done) => done(shut()),
    destroy(err, done) {
      socket.destroy();
      done(err);
    },
  });
  stream.on("error", () => {});
  let ended = false;
  const end = () => {
    if (!ended) stream.push(null);
    ended = true;
  };

  // 收到的攒着，够一帧才拼：一帧几十 MB 的不能每来一段就拼一遍
  let [chunks, have, need] = [[], 0, 2];
  let [parts, total, text] = [[], 0, false];
  /** 拿出头一帧：`[头一个字节, 内容]`；不够的回 undefined，`need` 是要攒到多少。 */
  const next = () => {
    if (have < need) return undefined;
    const all = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks);
    chunks = [all];
    const short = all[1] & 127;
    const at = short === 126 ? 4 : short === 127 ? 10 : 2;
    if (have < at) return void (need = at);
    const size = short === 126 ? all.readUInt16BE(2) : short === 127 ? Number(all.readBigUInt64BE(2)) : short;
    // 浏览器发的都蒙着
    if (!(all[1] & 128) || total + size > MESSAGE) return void stream.destroy();
    if (have < at + 4 + size) return void (need = at + 4 + size);
    const mask = all.subarray(at, at + 4);
    const body = Buffer.from(all.subarray(at + 4, at + 4 + size));
    for (let i = 0; i < size; i += 1) body[i] ^= mask[i & 3];
    const rest = all.subarray(at + 4 + size);
    [chunks, have, need] = [[rest], rest.length, 2];
    return [all[0], body];
  };
  const receive = (chunk) => {
    chunks.push(chunk);
    have += chunk.length;
    for (let got = next(); got && !stream.destroyed; got = next()) {
      const [first, body] = got;
      const kind = first & 15;
      // 收到了还没读的，读完、答完再走
      if (kind === 8) return end(stream.once("end", () => setImmediate(shut)));
      if (kind === 9) frame(10, body);
      if (kind > 2) continue;
      if (kind) text = kind === 1;
      parts.push(body);
      total += body.length;
      if (!(first & 128)) continue;
      const whole = Buffer.concat(parts);
      [parts, total] = [[], 0];
      if (!stream.push(text ? whole.toString() : whole)) socket.pause();
    }
  };
  socket.on("data", receive);
  socket.on("close", () => {
    over = true;
    if (stream.destroyed) return;
    end();
    if (stream.readableLength) stream.once("end", () => stream.destroy());
    else stream.destroy();
  });
  if (head.length) receive(head);
  return stream;
}

/** 命令的完整路径，照 PATH 找；没有是 null。不看当前目录：不然仓库里放一个 git.exe，就会被当成 git 运行。 */
function which(name, env) {
  const ends = process.platform === "win32" && !/\.(exe|com|cmd|bat)$/i.test(name) ? [".exe", ".com", ".cmd", ".bat"] : [""];
  const dirs = /[\\/]/.test(name) ? [""] : (env.PATH ?? process.env.PATH ?? "").split(path.delimiter).filter((dir) => path.isAbsolute(dir));
  for (const dir of dirs) {
    for (const end of ends) {
      const full = path.join(dir, name.replace(/^~(?=[\\/])/, () => os.homedir()) + end);
      try {
        fs.accessSync(full, fs.constants.X_OK);
        if (fs.statSync(full).isFile()) return full;
      } catch {
        // 不在这里
      }
    }
  }
  return null;
}

/** `.cmd`、`.bat`（npm 装的命令都是）只能经 cmd.exe 起：各个参数加引号，在引号里也会变样的字不收。 */
function batch(file, args) {
  const words = [file, ...args].map((word) => {
    const text = String(word);
    if (/["%\r\n\0]/.test(text)) throw fail(`不能传给 ${path.basename(file)} 的参数：${text}`, { code: codes.BAD_PARAMS, en: `Cannot pass this argument to ${path.basename(file)}: ${text}` });
    return `"${text.replace(/\\+$/, "$&$&")}"`;
  });
  return [process.env.ComSpec ?? "cmd.exe", ["/d", "/v:off", "/s", "/c", `"${words.join(" ")}"`]];
}

/** `pid` 起的程序，一层层往下。没有 `ps` 的是空的。 */
function under(pid) {
  const listed = spawnSync("ps", ["-A", "-o", "pid=", "-o", "ppid="], { encoding: "utf8" }).stdout ?? "";
  const pairs = listed.split("\n").map((line) => line.trim().split(/\s+/).map(Number));
  const found = [pid];
  for (const parent of found) found.push(...pairs.filter((pair) => pair[1] === parent).map(([child]) => child));
  return found.slice(1);
}

/** 结束一个程序和它起的：只结束 cmd.exe、`sh -c`，它起的那个还在。 */
function end(child) {
  if (process.platform !== "win32") {
    for (const pid of [child.pid, ...under(child.pid)]) {
      try {
        process.kill(pid);
      } catch {
        // 已经退出了
      }
    }
    return;
  }
  const taskkill = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "taskkill.exe");
  spawn(taskkill, ["/pid", String(child.pid), "/t", "/f"], { windowsHide: true, stdio: "ignore" }).on("error", () => child.kill());
}

/**
 * 运行一个程序，回 `{file, code, stdout, stderr}`：`file` 是它的完整路径，退出码不是 0 也照回，自己看 `code`。
 * 没有这个程序抛 `MISSING`，`timeout`（毫秒）里没做完抛 `TIMEOUT`。
 *
 * `command` 是名字或完整路径，写几个的用头一个有的；Windows 上 npm 装的命令也起得来。`signal` 是处理函数收到的
 * 那个，kuaid 不等了就结束它。`env` 加在现在的环境变量上，`input` 写进它的标准输入，`encoding` 写 `"buffer"`
 * 的回原样的字节。
 */
async function run(command, args = [], { signal, timeout = 20_000, cwd, env = {}, input = "", encoding = "utf8" } = {}) {
  const names = [command].flat();
  const file = names.map((name) => which(name, env)).find(Boolean);
  if (!file) throw fail(`未找到命令 ${names[0]}`, { code: codes.MISSING, en: `Command not found: ${names[0]}` });
  if (cwd && !fs.existsSync(cwd)) throw fail(`目录不存在：${cwd}`, { code: codes.MISSING, en: `No such directory: ${cwd}` });
  signal?.throwIfAborted();
  const cmd = process.platform === "win32" && /\.(cmd|bat)$/i.test(file);
  const child = spawn(...(cmd ? batch(file, args) : [file, args.map(String)]), {
    cwd,
    env: { ...process.env, ...env },
    windowsHide: true,
    windowsVerbatimArguments: cmd,
  });
  let timer;
  let stop;
  try {
    return await new Promise((resolve, reject) => {
      const give = (err) => {
        end(child);
        // 它起的程序可能还开着这两个管子：不等它们关
        for (const pipe of [child.stdin, child.stdout, child.stderr]) pipe.destroy();
        reject(err);
      };
      timer = setTimeout(() => give(fail(`${names[0]} 没有响应`, { code: codes.TIMEOUT, en: `No response from ${names[0]}` })), timeout);
      stop = () => give(signal.reason);
      signal?.addEventListener("abort", stop, { once: true });
      let size = 0;
      const kept = [child.stdout, child.stderr].map((pipe) => {
        const chunks = [];
        pipe.on("data", (some) => {
          size += some.length;
          if (size > 64 << 20) give(fail(`${names[0]} 输出的内容过多`, { en: `${names[0]} printed too much` }));
          else chunks.push(some);
        });
        return chunks;
      });
      child.on("error", reject);
      child.on("close", (code) => {
        const [stdout, stderr] = kept.map((chunks) => (encoding === "buffer" ? Buffer.concat(chunks) : Buffer.concat(chunks).toString(encoding)));
        resolve({ file, code: code ?? -1, stdout, stderr });
      });
      child.stdin.on("error", () => {}).end(input);
    });
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", stop);
  }
}

/**
 * 页面、面板：`all` 是清单里的编号 → `{show, actions, every, close}`。回 `{methods, on, refresh, views}`，
 * 前两样交给 `serve`：`kuai.serve({ ...pages.methods }, { on: pages.on })`。
 *
 * - `show(view)`：现在该是什么样，回 `{title, side, buttons, blocks}`，或者 `webPage` 回的那份、
 *   `{terminal}`。打开、点了左栏、`refresh()` 时都来问它；和上次不一样的几样才发出去。
 * - `actions`：按钮、表单的编号 → `({item, values, by}, view) => 结果`，做完自动 `refresh()`。
 * - `every`：开着的时候隔多少毫秒 `refresh()` 一次；没人看就不做。
 * - `close(view)`：关了。
 *
 * `view` 是开着的一个：`{key, id, target, item, by}`，`item` 是左栏选着的那一项，`target` 是面板对着的会话；
 * 自己要记什么就放在它上面。`refresh(哪些)` 重新问一遍开着的，`哪些(view)` 不写就是全部。
 */
function pages(all) {
  const open = new Map();
  // 一个视图一件件来：先算的先发，后算的不会被盖住
  const turn = (view, work) => (view.turn = view.turn.catch(() => {}).then(work));
  const draw = async (view) => {
    const { close, ...content } = (await all[view.id].show(view)) ?? {};
    return { close, content: { item: view.item, ...content } };
  };
  const again = async (view) => {
    // 网页、终端自己会变，不重开
    if (!open.has(view.key) || view.last.web || view.last.terminal) return;
    const { content } = await draw(view);
    const changed = Object.entries(content).filter(([name, value]) => JSON.stringify(value) !== JSON.stringify(view.last[name]));
    if (!changed.length || !open.has(view.key)) return;
    notify("view.changed", { key: view.key, ...Object.fromEntries(changed) });
    view.last = { ...view.last, ...content };
  };
  const refresh = (which = () => true) =>
    Promise.all(
      [...open.values()].filter(which).map((view) => turn(view, () => again(view).catch((err) => void errorOf("view.changed", err)))),
    ).then(() => {});
  const shut = (view) => {
    clearInterval(view.timer);
    open.delete(view.key);
    view.shut?.();
    all[view.id].close?.(view);
  };
  const find = (key) => {
    const view = open.get(key);
    if (!view) throw fail("页面已关闭", { code: codes.MISSING, en: "The page is closed" });
    return view;
  };
  const methods = {
    async "view.open"({ key, page, panel, target, item = "", by }) {
      const id = page || panel;
      if (!Object.hasOwn(all, id)) throw fail(`没有这个页面：${id}`, { code: codes.MISSING, en: `No such page: ${id}` });
      const view = { key, id, target, item, by, last: {}, turn: Promise.resolve() };
      const { close, content } = await draw(view);
      Object.assign(view, { last: content, shut: close });
      open.set(key, view);
      // 上一次还没问完的不再问
      const tick = async () => {
        if (view.asking) return;
        view.asking = true;
        await refresh((one) => one === view);
        view.asking = false;
      };
      if (all[id].every) view.timer = setInterval(tick, all[id].every);
      // 这个回答发出去之前不说变了的
      view.turn = new Promise((resolve) => setImmediate(resolve));
      return content;
    },
    async "view.select"({ key, item }) {
      const view = find(key);
      view.item = item;
      await turn(view, () => again(view));
      return { item };
    },
    async "view.action"({ key, action, item, values, by }) {
      const view = find(key);
      const actions = all[view.id].actions ?? {};
      if (!Object.hasOwn(actions, action)) throw fail(`没有这个操作：${action}`, { code: codes.MISSING, en: `No such action: ${action}` });
      const done = await actions[action]({ item, values, by }, view);
      await refresh();
      return done;
    },
  };
  const on = {
    "view.close"({ key }) {
      const view = open.get(key);
      if (view) shut(view);
    },
  };
  return { methods, on, refresh, views: () => [...open.values()] };
}

/** 触发器该运行了：`key` 是 `trigger.watch` 给的，`summary` 写进运行记录。盯的东西任务自己也会改的，`at` 写
 * 最近一次改动的时刻（`Date.now()` 那样的毫秒）：是它运行时改的就不再运行。 */
function fired(key, summary = "", at) {
  notify("trigger.fired", { key, summary, at });
}

/** 触发器盯不了了：`err` 是原因（`fail(…)`），写进任务。自己接着试，好了再叫一次，不带 `err`。 */
function trouble(key, err) {
  notify("trigger.state", { key, ...(err ? { error: errorOf("trigger.state", err) } : {}) });
}

/** 正在做的这一步（`step.run`）的输出，接在后面。`key` 是请求里的。 */
function output(key, text) {
  if (text) notify("step.output", { key, text });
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

/** 文件正被别的程序占着（杀毒、同步盘、备份）的，隔一会儿再试，最多约 1 秒。 */
function patient(work) {
  for (let left = 20; ; left--) {
    try {
      return work();
    } catch (err) {
      if (left === 0 || !["EPERM", "EACCES", "EBUSY"].includes(err.code)) throw err;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
    }
  }
}

/**
 * 读数据目录里的一个 JSON 文件，没有的是 `fallback`。内容坏了的（写到一半断电）改名成 `.broken` 留着，用上一份
 * （`.bak`）。读不了的抛错：当成没有的话，下次 `save` 就把原来的盖掉了。
 */
function load(name, fallback) {
  const file = path.join(dataDir(), name);
  const read = () => {
    try {
      return patient(() => fs.readFileSync(file, "utf8"));
    } catch (err) {
      if (err.code === "ENOENT") return null;
      throw fail(`无法读取 ${file}：${err.message}`, { en: `Cannot read ${file}: ${err.message}` });
    }
  };
  for (let text = read(); text !== null; text = read()) {
    try {
      return JSON.parse(text);
    } catch (err) {
      log(`${file} 已损坏，改名为 ${name}.broken：${err.message}`);
      patient(() => fs.renameSync(file, `${file}.broken`));
      // 上一份也坏了的，下一圈读出来再看；用过就没有了，不会一直转
      if (fs.existsSync(`${file}.bak`)) patient(() => fs.renameSync(`${file}.bak`, file));
    }
  }
  return fallback;
}

/** 存成数据目录里的一个 JSON 文件，上一份留成 `.bak`。先写到旁边再换上去：写到一半被结束，原来的还在。 */
function save(name, value) {
  const file = path.join(dataDir(), name);
  const next = `${file}.new`;
  const text = JSON.stringify(value);
  const write = () => {
    const out = fs.openSync(next, "w", 0o600);
    try {
      fs.writeFileSync(out, text);
      // 真写到盘上了再换：不然断电以后可能只剩个空文件
      fs.fsyncSync(out);
    } finally {
      fs.closeSync(out);
    }
  };
  try {
    patient(write);
    try {
      patient(() => fs.copyFileSync(file, `${file}.bak`));
    } catch (err) {
      // 头一次存还没有上一份；别的只是少留一份，照样存
      if (err.code !== "ENOENT") log(`无法写入 ${file}.bak：${err.message}`);
    }
    patient(() => fs.renameSync(next, file));
  } catch (err) {
    throw fail(`无法写入 ${file}：${err.message}`, { en: `Cannot write ${file}: ${err.message}` });
  }
}

/** 错误写成协议的样子。不是 `fail` 出来的把堆栈写进日志。 */
function errorOf(method, err) {
  if (err instanceof Failure) {
    const data = { ...(err.en ? { en: err.en } : {}), ...(err.retry === undefined ? {} : { retry_ms: err.retry }) };
    return { code: err.code, message: err.message, ...(Object.keys(data).length ? { data } : {}) };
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
 * - `closing`：kuaid 要停它了，还攒着没说、没存的在这里做完（半秒内），做完就退出。
 * - `lanes`：能同时处理几个请求，多的 kuaid 排着。默认 `{ watch: 4, act: 4 }`，`act` 是做得久的那几种（见
 *   docs/protocol.md）；一次只做一件的写 1。
 */
function serve(methods, { start, on = {}, closing, lanes } = {}) {
  // 标准输出是协议用的：顺手写的 console.log 改到日志里
  console.log = console.info = console.debug = console.error;

  const initialize = async (params) => {
    Object.assign(settings, params.settings);
    await start?.(params);
    return { protocol: PROTOCOL, methods: Object.keys(methods), ...(lanes ? { lanes } : {}) };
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
  let leaving = false;
  const leave = async () => {
    if (leaving) return;
    leaving = true;
    try {
      await closing?.();
    } catch (err) {
      errorOf("closing", err);
    }
    // 都写出去了再走
    process.stdout.write("", () => process.exit(0));
  };
  process.stdin.on("end", leave).on("error", leave);
  process.stdout.on("error", () => process.exit(0));
}

module.exports = {
  PROTOCOL,
  ask,
  askUser,
  codes,
  dataDir,
  dirty,
  fail,
  fetch: fetchAny,
  fired,
  keep,
  load,
  log,
  memory,
  notice,
  notify,
  output,
  pages,
  progress,
  run,
  save,
  serve,
  sessions,
  settings,
  trouble,
  webPage,
  webSocket,
};
