// 写 agent 实现用的几样通用东西：标准输入输出上的 JSON-RPC、记录的游标。不依赖别的包。
//
// 插件装上去是整个目录拷走，所以各个插件目录里各放一份，内容一样。
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");

const UNSUPPORTED = -32001;
const METHOD_NOT_FOUND = -32601;
const BAD_PARAMS = -32602;
const PAGE = 200;

function fail(code, message) {
  return Object.assign(new Error(message), { code });
}

function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}

/** 各个会话盯着的记录文件：`at.session` → {file, at, watcher} */
const watching = new Map();

/**
 * 盯这个会话的记录文件：变了告诉 kuaid（`records.dirty`），它马上来读，不用勤着问。读记录时每次调；
 * 盯上了返回 true，放进回答的 `watched`。
 */
function watch(at, file) {
  const old = watching.get(at.session);
  if (old?.file === file) {
    old.at = at;
    return true;
  }
  unwatch(at.session);
  try {
    const entry = { file, at };
    const name = path.basename(file);
    // 装在目录上：文件被换掉也收得到；旁边别的会话的文件变了不算
    entry.watcher = fs.watch(path.dirname(file), (_event, changed) => {
      if (changed === null || String(changed).startsWith(name)) send({ method: "records.dirty", params: { at: entry.at } });
    });
    entry.watcher.on("error", () => unwatch(at.session));
    watching.set(at.session, entry);
    return true;
  } catch {
    return false;
  }
}

function unwatch(session) {
  watching.get(session)?.watcher?.close();
  watching.delete(session);
}

/**
 * 在标准输入输出上应答。`requests`：方法名 → 回答（抛出带 code 的错误就回错误）；`notifications`：kuaid 发的
 * 通知。`ping` 自己回。
 */
function serve(requests, notifications = {}) {
  const input = readline.createInterface({ input: process.stdin });
  // kuaid 关了输入就退出（盯着文件时进程不会自己结束）
  input.on("close", () => process.exit(0));
  input.on("line", (line) => {
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const { id, method, params = {} } = message;
    if (id === undefined) {
      if (method === "ping") send({ method: "pong", params: { n: params.n } });
      else notifications[method]?.(params);
      return;
    }
    const handler = requests[method];
    if (!handler) {
      send({ id, error: { code: METHOD_NOT_FOUND, message: `no such method: ${method}` } });
      return;
    }
    try {
      send({ id, result: handler(params) });
    } catch (err) {
      console.error(`${method}: ${err.stack ?? err}`);
      send({ id, error: { code: err.code ?? UNSUPPORTED, message: String(err.message ?? err) } });
    }
  });
}

/** 一个文件里的各行 JSON；没写完的最后一行、读不了的行不要。 */
function jsonLines(text) {
  const lines = text.split("\n");
  if (!text.endsWith("\n")) lines.pop();
  const entries = [];
  for (const line of lines) {
    if (line.trim() === "") continue;
    try {
      entries.push(JSON.parse(line));
    } catch {
      // 读到一半的行
    }
  }
  return entries;
}

/** 文件开头 `bytes` 个字节（`fromEnd` 时是末尾），读不了是空的。 */
function slice(file, bytes, fromEnd = false) {
  let handle;
  try {
    handle = fs.openSync(file, "r");
    const size = fs.fstatSync(handle).size;
    const buffer = Buffer.alloc(Math.min(size, bytes));
    const read = fs.readSync(handle, buffer, 0, buffer.length, fromEnd ? size - buffer.length : 0);
    return buffer.subarray(0, read).toString("utf8");
  } catch {
    return "";
  } finally {
    if (handle !== undefined) fs.closeSync(handle);
  }
}

/**
 * 一份记录文件读成条目。读过的记着，文件没变不重读。`digest(entries)` 把各行算成
 * `{items, info, through, open}`：条目（不带 `rev`）、会话信息、到第几轮、最后一轮完没完。
 */
class Book {
  constructor(file, digest) {
    this.file = file;
    this.digest = digest;
    this.stamp = "";
    this.generation = 1;
    // 每次读到变化加一；条目记着自己是哪一次变的
    this.epoch = 0;
    this.items = [];
    this.info = {};
    this.infoChanged = 0;
    this.through = 0;
    this.open = false;
    this.gone = false;
  }

  refresh() {
    let stat;
    try {
      stat = fs.statSync(this.file);
    } catch {
      this.gone = this.stamp !== "";
      return;
    }
    this.gone = false;
    const stamp = `${stat.size}:${stat.mtimeMs}`;
    if (stamp === this.stamp) return;
    let text;
    try {
      text = fs.readFileSync(this.file, "utf8");
    } catch {
      return;
    }
    this.stamp = stamp;
    const { items, info, through, open } = this.digest(jsonLines(text));
    // 和上次比：哪几条变了；前面的条目对不上了（记录被重写、回到前面另起了一支）就换一代
    this.epoch += 1;
    const before = new Map(this.items.map((entry) => [entry.rec.id, entry]));
    const kept = this.items.every((entry, index) => items[index]?.id === entry.rec.id);
    if (!kept) {
      this.generation += 1;
      before.clear();
    }
    this.items = items.map((item) => {
      const text = JSON.stringify(item);
      const old = before.get(item.id);
      if (old && old.text === text) return old;
      return { rec: { ...item, rev: (old?.rec.rev ?? 0) + 1 }, text, changed: this.epoch };
    });
    if (JSON.stringify(info) !== JSON.stringify(this.info)) {
      this.info = info;
      this.infoChanged = this.epoch;
    }
    this.through = through;
    this.open = open;
  }

  /** `records.read` 的回答。`boot` 是这个进程的记号：进程重起以后旧的游标都不认。 */
  answer(boot, ask) {
    const gen = `${boot}-${this.generation}`;
    const out = { state: "ok", gen, items: [], tail: "", head: "", more_before: false, more_after: false, through: this.through, open_turn: this.open };
    if (this.gone) return { ...out, state: "gone" };
    const entries = this.items;
    const limit = ask.limit > 0 ? Math.min(ask.limit, 2000) : PAGE;
    const mode = ask.mode ?? "open";
    if (mode === "open") {
      const start = Math.max(0, entries.length - limit);
      out.items = entries.slice(start).map((entry) => entry.rec);
      out.head = String(start);
      out.tail = `${this.epoch}:${start}`;
      out.more_before = start > 0;
      out.info = this.info;
    } else if (ask.gen !== gen) {
      // 这一代没了：只回现在的代次，kuaid 看到对不上会重新 open
    } else if (mode === "tail") {
      const [epoch, floor] = String(ask.tail ?? "").split(":").map(Number);
      if (!Number.isInteger(epoch) || !Number.isInteger(floor) || floor > entries.length) return { ...out, state: "cursor" };
      out.items = entries.slice(floor).filter((entry) => entry.changed > epoch).map((entry) => entry.rec);
      out.tail = `${this.epoch}:${floor}`;
      if (this.infoChanged > epoch) out.info = this.info;
    } else {
      const start = Number(ask.head);
      if (!Number.isInteger(start) || start > entries.length) return { ...out, state: "cursor" };
      const from = Math.max(0, start - limit);
      out.items = entries.slice(from, start).map((entry) => entry.rec);
      out.head = String(from);
      out.more_before = from > 0;
    }
    return out;
  }
}

/** 没有记录文件时的回答（还没说第一句话）。 */
function emptyAnswer(boot) {
  return { state: "ok", gen: `${boot}-0`, items: [], tail: "0:0", head: "0", info: { turn: 0 } };
}

/** 参数表里 `names` 后面的那个值（`--flag 值`、`--flag=值`）；没有是 undefined。 */
function flag(argv, ...names) {
  for (let index = 0; index < argv.length; index++) {
    if (names.includes(argv[index]) && index + 1 < argv.length) return argv[index + 1];
    const at = argv[index].indexOf("=");
    if (at > 0 && names.includes(argv[index].slice(0, at))) return argv[index].slice(at + 1);
  }
  return undefined;
}

function samePath(a, b) {
  const path = require("node:path");
  const clean = (text) => path.resolve(text).replace(/[/\\]+$/, "");
  return process.platform === "win32" ? clean(a).toLowerCase() === clean(b).toLowerCase() : clean(a) === clean(b);
}

module.exports = { BAD_PARAMS, Book, METHOD_NOT_FOUND, UNSUPPORTED, emptyAnswer, fail, flag, jsonLines, samePath, send, serve, slice, unwatch, watch };
