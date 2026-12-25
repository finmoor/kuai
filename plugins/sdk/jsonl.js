// 读一行一条 JSON 的记录文件（AI 程序多是这样存对话的）：从上次读到的地方接着读，攒成条目，答 `records.read`；
// 在许多份里找字，答 `sessions.search`。
// Copyright (c) 2026 Finn，MIT 许可（SPDX-License-Identifier: MIT），全文在 Kuai 仓库的 plugins/sdk/LICENSE。
//
// 和 kuai.js 一起用，也是每个插件目录里各放一份，不要改（源文件是 Kuai 仓库的 plugins/sdk/jsonl.js）。
// 写法见 plugins/docs/session.md 的「用 jsonl.js 读」。
//
//   const { Books } = require("./jsonl.js");
//   const books = new Books((items) => ({ add(entry) { items.put({ id: entry.id, … }); } }));
//   const answer = await books.read(file, ask);
"use strict";

const fs = require("node:fs");
const path = require("node:path");

const { dirty } = require("./kuai.js");

/** 这个进程的记号：进程重起以后，以前给的游标都不认。 */
const BOOT = Date.now().toString(36);
/** 不说要几条时一页几条、最多几条。 */
const PAGE = 200;
const PAGE_MAX = 2000;
/** 一次先读这么多字节，不够的下一次加倍，最多到后一个：读完一截让别的请求先走。 */
const CHUNK = 64 << 10;
const CHUNK_MAX = 4 << 20;
/** 接着读以前，看上次读到的地方前面这么多字节还是不是原来的：文件被重写过的要从头读。 */
const SEAM = 256;
/** 手上最多留几份读过的。 */
const KEPT = 32;
/** 搜对话：命中的字前后各留这么多字（kuaid 再截短），一个对话最多给几条。 */
const AROUND = 300;
const HITS = 20;

const NEWLINE = 0x0a;

/** 从 `from` 起各行的字，一截一批；没写完的最后一行不要。每批带着读到了哪（字节）。 */
async function* batches(handle, from) {
  let at = from;
  // 读了、还没等到换行的几截
  let rest = [];
  let waiting = 0;
  for (let size = CHUNK; ; size = Math.min(size * 2, CHUNK_MAX)) {
    const buffer = Buffer.allocUnsafe(size);
    const { bytesRead } = await handle.read(buffer, 0, size, at + waiting);
    if (bytesRead === 0) return;
    const chunk = buffer.subarray(0, bytesRead);
    const end = chunk.lastIndexOf(NEWLINE) + 1;
    if (end === 0) {
      rest.push(chunk);
      waiting += bytesRead;
      continue;
    }
    const whole = Buffer.concat([...rest, chunk.subarray(0, end)]);
    [rest, waiting] = [[chunk.subarray(end)], bytesRead - end];
    at += whole.length;
    yield { at, lines: whole.toString("utf8", 0, whole.length - 1).split("\n"), seam: Buffer.from(whole.subarray(-SEAM)) };
  }
}

/** 一行 → 一条；空行、写坏了的是 undefined。 */
function parse(line) {
  if (line.trim() === "") return undefined;
  try {
    const entry = JSON.parse(line);
    return entry && typeof entry === "object" ? entry : undefined;
  } catch {
    return undefined;
  }
}

/** 文件里的各条，从头一条条给。`only(行)` 回假的不解析，直接跳过。 */
async function* entries(file, only = () => true) {
  const handle = await fs.promises.open(file, "r");
  try {
    for await (const { lines } of batches(handle, 0)) {
      for (const line of lines) {
        const entry = only(line) ? parse(line) : undefined;
        if (entry) yield entry;
      }
    }
  } finally {
    await handle.close();
  }
}

/** 文件开头 `bytes` 个字节里的各条，切断了的那一行不要。读不了是空的。`only` 同 [`entries`]；`end`：看末尾。 */
function peek(file, bytes, { end = false, only = () => true } = {}) {
  let handle;
  try {
    handle = fs.openSync(file, "r");
    const { size } = fs.fstatSync(handle);
    const buffer = Buffer.alloc(Math.min(size, bytes));
    const read = fs.readSync(handle, buffer, 0, buffer.length, end ? size - buffer.length : 0);
    const lines = buffer.toString("utf8", 0, read).split("\n");
    if (end && size > bytes) lines.shift();
    lines.pop();
    return lines.filter(only).map(parse).filter(Boolean);
  } catch {
    return [];
  } finally {
    if (handle !== undefined) fs.closeSync(handle);
  }
}

/** 攒着的条目。读记录的往里放：`put` 放一条，`info` 是会话信息，`open` 是最后一轮还没写完。 */
class Items {
  constructor(epoch) {
    this.epoch = epoch;
    this.list = [];
    this.places = new Map();
    this.info = {};
    this.open = false;
  }

  /** 编号是 `id` 的那一条，没有是 undefined。不要直接改它：改好了再 `put`。 */
  get(id) {
    return this.list[this.places.get(id)]?.rec;
  }

  /** 放一条：编号没见过的接在最后，见过的换掉原来那条、位置不动。`rev` 不用写。 */
  put(item) {
    const at = this.places.get(item.id);
    if (at === undefined) {
      this.places.set(item.id, this.list.length);
      this.list.push({ rec: { ...item, rev: 1 }, changed: this.epoch });
      return;
    }
    const { rec, changed } = this.list[at];
    if (same(item, rec)) return;
    // 一次读里改了几回只算一回
    this.list[at] = { rec: { ...item, rev: changed === this.epoch ? rec.rev : rec.rev + 1 }, changed: this.epoch };
  }

  /** 从头又读了一遍：和原来的 `old` 比，没变的照旧。前面的对不上了（记录被重写、换了一支）回假。 */
  follow(old) {
    if (!old.list.every(({ rec }, at) => this.list[at]?.rec.id === rec.id)) return false;
    old.list.forEach((one, at) => {
      const { rec } = this.list[at];
      if (same(rec, one.rec)) this.list[at] = one;
      else rec.rev = one.rec.rev + 1;
    });
    return true;
  }
}

function same(a, b) {
  return JSON.stringify({ ...a, rev: 0 }) === JSON.stringify({ ...b, rev: 0 });
}

/**
 * 一份记录文件。`reader(items, file)` 造一个从头读的，`file` 是这份文件（旁边还有别的要读时用）：
 *
 * - `add(entry)`：收一条，往 `items` 里放。接不上（不是跟着上一条写的）回 `false`，会从头再读一遍。
 * - `pick(entries)`：从头读时先问它哪几条算数、照什么先后，不写就是全部。
 * - `end(stopped)`：每次读到末尾叫它，不写就是没有。先留着、要看后面怎么写的（出了错，程序可能自己再试），在这里定：
 *   `stopped` 是程序停着，不会接着写了。
 */
class Book {
  constructor(file, reader) {
    this.file = file;
    this.make = reader;
    this.generation = 1;
    // 每次读到变化加一；条目记着自己是哪一次变的
    this.epoch = 0;
    this.items = new Items(0);
    this.infoChanged = 0;
    this.stamp = "";
    this.stopped = false;
    this.missing = false;
    this.reading = null;
    this.reader = null;
    this.at = 0;
  }

  /** 文件变了就接着读。同时来的几次一起等。`stopped`：见 `end`。 */
  refresh(stopped) {
    this.reading ??= this.read(stopped).finally(() => {
      this.reading = null;
    });
    return this.reading;
  }

  async read(stopped) {
    let handle;
    try {
      handle = await fs.promises.open(this.file, "r");
    } catch (err) {
      this.missing = err.code === "ENOENT";
      // 别的错是一时打不开，手上有的照旧
      if (!this.missing && this.stamp === "") throw err;
      return;
    }
    try {
      this.missing = false;
      const { ino, size, mtimeMs } = await handle.stat();
      const stamp = `${ino}:${size}:${mtimeMs}`;
      if (stamp === this.stamp && (this.stopped || !stopped)) return;
      this.epoch += 1;
      const info = JSON.stringify(this.items.info);
      if (!(await this.more(handle, ino, size, stopped))) await this.again(handle, stopped);
      if (JSON.stringify(this.items.info) !== info) this.infoChanged = this.epoch;
      [this.stamp, this.ino, this.stopped] = [stamp, ino, stopped];
    } finally {
      await handle.close();
    }
  }

  /** 接着上次的往下读。接不上回假。 */
  async more(handle, ino, size, stopped) {
    if (!this.reader || ino !== this.ino || size < this.at) return false;
    const seam = Buffer.alloc(this.seam.length);
    await handle.read(seam, 0, seam.length, this.at - seam.length);
    if (!seam.equals(this.seam)) return false;
    this.items.epoch = this.epoch;
    // 读到一半出了错：条目可能已经放进去几条，下次从头来
    const { reader } = this;
    this.reader = null;
    for await (const { lines, at, seam } of batches(handle, this.at)) {
      for (const line of lines) {
        const entry = parse(line);
        if (entry && reader.add(entry) === false) return false;
      }
      [this.at, this.seam] = [at, seam];
    }
    reader.end?.(stopped);
    this.reader = reader;
    return true;
  }

  async again(handle, stopped) {
    const items = new Items(this.epoch);
    const reader = this.make(items, this.file);
    const all = [];
    let [end, last] = [0, Buffer.alloc(0)];
    for await (const { lines, at, seam } of batches(handle, 0)) {
      for (const line of lines) {
        const entry = parse(line);
        if (!entry) continue;
        if (reader.pick) all.push(entry);
        else reader.add(entry);
      }
      [end, last] = [at, seam];
    }
    if (reader.pick) for (const entry of reader.pick(all)) reader.add(entry);
    reader.end?.(stopped);
    if (!items.follow(this.items)) this.generation += 1;
    [this.items, this.reader, this.at, this.seam] = [items, reader, end, last];
  }

  /** `records.read` 的回答。先 `refresh`。 */
  answer(ask) {
    const gen = `${BOOT}-${this.generation}`;
    const { list, open, info } = this.items;
    const out = { state: "ok", gen, items: [], tail: "", head: "", more_before: false, open_turn: open };
    const limit = ask.limit > 0 ? Math.min(ask.limit, PAGE_MAX) : PAGE;
    const mode = ask.mode ?? "open";
    // 运行中、还没读到过的：说了第一句话才有文件
    if (this.missing && (this.stamp !== "" || !ask.at)) return { ...out, state: "gone" };
    if (mode === "open") {
      const start = Math.max(0, list.length - limit);
      return { ...out, items: list.slice(start).map(({ rec }) => rec), head: String(start), tail: `${this.epoch}:${start}`, more_before: start > 0, info };
    }
    // 这一代没了：只回现在的代次，kuaid 看到对不上会重新打开
    if (ask.gen !== gen) return out;
    if (mode === "tail") {
      const [epoch, floor] = String(ask.tail ?? "").split(":").map(Number);
      if (!Number.isInteger(epoch) || !Number.isInteger(floor) || floor > list.length) return { ...out, state: "cursor" };
      const items = list.slice(floor).filter(({ changed }) => changed > epoch).map(({ rec }) => rec);
      return { ...out, items, tail: `${this.epoch}:${floor}`, ...(this.infoChanged > epoch ? { info } : {}) };
    }
    const start = Number(ask.head);
    if (!Number.isInteger(start) || start > list.length) return { ...out, state: "cursor" };
    const from = Math.max(0, start - limit);
    return { ...out, items: list.slice(from, start).map(({ rec }) => rec), head: String(from), more_before: from > 0 };
  }
}

/** 各个会话盯着的记录文件：`at.session` → {file, at, watcher} */
const watching = new Map();

/** 盯这个会话的记录文件，变了告诉 kuaid（`records.dirty`）。盯上了回真。 */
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
      if (changed === null || String(changed).startsWith(name)) dirty(entry.at);
    });
    entry.watcher.on("error", () => unwatch(at.session));
    watching.set(at.session, entry);
    return true;
  } catch {
    return false;
  }
}

/** 会话关了：不再盯它的文件。 */
function unwatch(session) {
  watching.get(session)?.watcher?.close();
  watching.delete(session);
}

/** 读过的各份记录文件。`reader` 见 [`Book`]。 */
class Books {
  constructor(reader) {
    this.reader = reader;
    this.books = new Map();
  }

  /**
   * 答一次 `records.read`。`file` 空着是没有这个文件：运行中的还没说第一句话，没在跑的是记录没了。`stopped`：程序停着，
   * 不会接着写了；不写的，没在跑的算停着。
   */
  async read(file, ask, stopped = !ask.at) {
    if (!file) return { state: ask.at ? "ok" : "gone", gen: `${BOOT}-0`, items: [], tail: "0:0", head: "0", info: { turn: 0 } };
    const book = this.books.get(file) ?? new Book(file, this.reader);
    // 最近用过的排在后面，多了的从前面去掉
    this.books.delete(file);
    this.books.set(file, book);
    if (this.books.size > KEPT) this.books.delete(this.books.keys().next().value);
    // 先盯上再读：读的时候又写了的也收得到
    const watched = Boolean(ask.at) && watch(ask.at, file);
    await book.refresh(stopped);
    const answer = book.answer(ask);
    return watched ? { ...answer, watched } : answer;
  }
}

/** 一个字在 JSON 原文里的几种写法：原样的，和有的程序写成的 `\u91cd`、`\u003c`、`\/`。照字节的样子。 */
function spelled(char) {
  const all = [Buffer.from(char).toString("latin1")];
  if (/[^\0-\x7f]|[<>&'/]/.test(char)) {
    all.push(char.replace(/[^]/g, (unit) => `\\u${unit.charCodeAt(0).toString(16).padStart(4, "0")}`));
  }
  return char === "/" ? [...all, "\\/"] : all;
}

/** `query` 在 JSON 原文里的样子，照字节找用；找不了的是 null，要都读出来看。 */
function rough(query) {
  // 照字节只有 ASCII 分得清大小写：别的有大小写的字从那里断开，拿最长的一段去找
  const parts = query.split(/(?![\0-\x7f])[\p{Lu}\p{Ll}\p{Lt}]/u);
  const longest = parts.reduce((a, b) => (b.length > a.length ? b : a));
  const chars = [...JSON.stringify(longest).slice(1, -1)].map(spelled);
  const plain = (text) => text.replace(/[\\^$.*+?()[\]{}|]/g, "\\$&");
  const pattern = chars.map((all) => (all.length > 1 ? `(?:${all.map(plain).join("|")})` : plain(all[0]))).join("");
  const size = chars.reduce((sum, all) => sum + Math.max(...all.map((one) => one.length)), 0);
  return pattern && { size, pattern: new RegExp(pattern, "i") };
}

/** 文件的原文里有没有。读不了的当没有。 */
async function holds(file, { size, pattern }) {
  let handle;
  try {
    handle = await fs.promises.open(file, "r");
    const buffer = Buffer.allocUnsafe(CHUNK_MAX);
    for (let last = ""; ; ) {
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
      if (bytesRead === 0) return false;
      // 正好断在两截中间的也要找得到
      const text = last + buffer.toString("latin1", 0, bytesRead);
      if (pattern.test(text)) return true;
      last = text.slice(text.length - size + 1);
    }
  } catch {
    return false;
  } finally {
    await handle?.close();
  }
}

/**
 * 答一次 `sessions.search`：从最近写的往前看，找够了、到时间了先回。
 *
 * - `files`：各份记录，每个有 `file`、`updated`（最近一次写的毫秒数），先后不管。
 * - `reader`：同 [`Books`] 的。
 * - `about(one)`：有命中的一份，回 `{ref, title}`；不算数的回空的。
 */
async function search(ask, files, reader, about) {
  const started = Date.now();
  const query = String(ask.query ?? "").trim();
  if (query === "") return { sessions: [] };
  const [word, raw] = [query.toLowerCase(), rough(query)];
  const list = files
    .map((one) => ({ one, updated: one.updated }))
    .filter(({ updated }) => !(updated >= ask.before))
    .sort((a, b) => b.updated - a.updated);
  const sessions = [];
  let at = 0;
  for (; at < list.length; at++) {
    const { one, updated } = list[at];
    const enough = sessions.length >= ask.limit || Date.now() - started >= ask.ms;
    // 至少看一份；停在两个不同的时刻中间：`until` 说的是那个时刻和之后的都看过了
    if (at > 0 && enough && updated !== list[at - 1].updated) break;
    if (raw && !(await holds(one.file, raw))) continue;
    const book = new Book(one.file, reader);
    try {
      await book.refresh(true);
    } catch (err) {
      // 一份读不了的不耽误别的
      console.error(`无法搜索 ${one.file}：${err.stack}`);
      continue;
    }
    const items = book.items.list.map(({ rec }) => rec);
    const hits = [];
    let more = 0;
    for (const { id, kind, text } of items) {
      const start = kind === "user" || kind === "assistant" ? String(text ?? "").toLowerCase().indexOf(word) : -1;
      if (start < 0) continue;
      if (hits.length === HITS) more += 1;
      else hits.push({ item: id, role: kind, text: text.slice(Math.max(0, start - AROUND), start + word.length + AROUND) });
    }
    const found = hits.length > 0 && (await about(one));
    if (found) sessions.push({ ...found, updated, hits, ...(more > 0 ? { more } : {}) });
  }
  return { sessions, ...(at < list.length ? { until: list[at - 1].updated } : {}) };
}

module.exports = { Books, entries, peek, search, unwatch };
