// 读 tar：从头走一遍，记下每个文件从第几个字节起。压过的（gzip）从头解到那里再读。
"use strict";

const { createReadStream } = require("node:fs");
const fs = require("node:fs/promises");
const { pipeline } = require("node:stream");
const zlib = require("node:zlib");

const { codes, fail } = require("./kuai.js");
const { text } = require("./tree.js");

const BLOCK = 512;
/** 长名字、附加的几样存在单独的一项里，比这大的不是正常的。 */
const NOTE_MAX = 1 << 20;
/** 稀疏文件最多这么多段。 */
const SPANS_MAX = 1 << 20;
/** 跳过去时每解这么多字节说一声。 */
const STEP = 32 << 20;
/** 稀疏文件里没存的，读出来是 0。 */
const ZEROS = Buffer.alloc(1 << 20);

const broken = () => fail("不是 tar 或文件不全", { code: codes.BROKEN, en: "Not a tar file, or incomplete" });

/** 没压过的：跳过去就是挪位置。 */
class Plain {
  static async open(source) {
    const plain = new Plain();
    plain.source = source;
    plain.file = await fs.open(source);
    plain.at = 0;
    return plain;
  }

  async take(length) {
    const buffer = Buffer.alloc(length);
    const { bytesRead } = await this.file.read(buffer, 0, length, this.at);
    this.at += bytesRead;
    return buffer.subarray(0, bytesRead);
  }

  async skip(length) {
    this.at += length;
  }

  async *chunks(length) {
    if (length <= 0) return;
    const start = this.at;
    this.at += length;
    yield* createReadStream(this.source, { start, end: start + length - 1 });
  }

  close() {
    return this.file.close();
  }
}

/** 压过的：只能从头解。 */
class Packed {
  static async open(source) {
    const packed = new Packed();
    packed.stream = pipeline(createReadStream(source), zlib.createGunzip(), () => {});
    packed.input = packed.stream[Symbol.asyncIterator]();
    packed.rest = Buffer.alloc(0);
    return packed;
  }

  /** 接下来的一块，最多 `length` 个字节；没有了是空的。 */
  async some(length) {
    while (this.rest.length === 0) {
      const { value, done } = await this.input.next();
      if (done) return this.rest;
      this.rest = value;
    }
    const part = this.rest.subarray(0, length);
    this.rest = this.rest.subarray(part.length);
    return part;
  }

  async *chunks(length) {
    for (let left = length; left > 0; ) {
      const part = await this.some(left);
      if (part.length === 0) return;
      left -= part.length;
      yield part;
    }
  }

  async take(length) {
    const parts = [];
    for await (const part of this.chunks(length)) parts.push(part);
    return Buffer.concat(parts);
  }

  /** `passed`：解过去多少字节了。 */
  async skip(length, signal, passed) {
    let done = 0;
    let told = 0;
    for await (const part of this.chunks(length)) {
      signal?.throwIfAborted();
      done += part.length;
      if (done - told < STEP) continue;
      told = done;
      passed?.(done, length);
    }
  }

  async close() {
    this.stream.destroy();
  }
}

const gzipped = (head) => head[0] === 0x1f && head[1] === 0x8b;

async function start(source) {
  const file = await fs.open(source);
  const head = Buffer.alloc(2);
  try {
    await file.read(head, 0, 2, 0);
  } finally {
    await file.close();
  }
  return gzipped(head) ? Packed.open(source) : Plain.open(source);
}

/** 开头的 512 个字节像不像 tar：压过的，或第一块的校验和对得上。 */
const is = (head) => gzipped(head) || (head.some((byte) => byte !== 0) && sound(head));

/** 到第一个 0 为止。 */
function field(block, at, length) {
  const part = block.subarray(at, at + length);
  const end = part.indexOf(0);
  return end < 0 ? part : part.subarray(0, end);
}

/** 八进制的数；最高位是 1 的是二进制（放不下时 GNU tar 这样写）。 */
function number(block, at, length) {
  if (block[at] & 0x80) return Number(BigInt(`0x${block.subarray(at, at + length).toString("hex")}`) & ((1n << BigInt(length * 8 - 1)) - 1n));
  return parseInt(field(block, at, length).toString("latin1").trim() || "0", 8);
}

/** 校验和：它自己的 8 个字节当空格算。 */
function sound(block) {
  let sum = 0;
  for (let at = 0; at < BLOCK; at += 1) sum += at >= 148 && at < 156 ? 32 : block[at];
  return sum === number(block, 148, 8);
}

/** 写在头里的几段：各 12 个字节的「从哪起」「多长」，`length` 是最多几段。 */
function spans(block, at, length) {
  const found = [];
  for (let n = 0; n < length && block[at + n * 24 + 12] !== 0; n += 1) {
    found.push([number(block, at + n * 24, 12), number(block, at + n * 24 + 12, 12)]);
  }
  return found;
}

/** 写成 `从哪起,多长,从哪起,多长…` 的几段。 */
function paired(numbers) {
  const found = [];
  for (let n = 0; n + 1 < numbers.length; n += 2) found.push([Number(numbers[n]), Number(numbers[n + 1])]);
  return found;
}

/** 写在内容开头的几段：一行一个数，头一个是有几段，补齐到一块。读到后面就是内容。 */
async function written(input) {
  const blocks = [];
  let wanted = 1;
  for (let lines = 0; lines < wanted; ) {
    const block = await input.take(BLOCK);
    if (block.length < BLOCK) throw broken();
    if (blocks.length === 0) {
      const count = parseInt(block.toString("latin1"), 10);
      if (!(count >= 0 && count <= SPANS_MAX)) throw broken();
      wanted = count * 2 + 1;
    }
    for (const byte of block) lines += Number(byte === 10);
    blocks.push(block);
  }
  return paired(Buffer.concat(blocks).toString("latin1").split("\n").slice(1, wanted));
}

/** `长度 名=值\n` 一条条的。 */
function notes(buffer) {
  const found = {};
  const pairs = [];
  for (let at = 0; at < buffer.length; ) {
    const space = buffer.indexOf(32, at);
    const length = parseInt(buffer.toString("latin1", at, space), 10);
    if (space < 0 || !(length > 0)) throw broken();
    const line = buffer.subarray(space + 1, at + length - 1);
    const equal = line.indexOf(61);
    const name = line.toString("utf8", 0, equal);
    found[name] = line.subarray(equal + 1);
    // 最早的写法：一段两条，名字都一样
    if (name === "GNU.sparse.offset" || name === "GNU.sparse.numbytes") pairs.push(found[name]);
    at += length;
  }
  if (pairs.length > 0) found["GNU.sparse.map"] = Buffer.from(pairs.join(","));
  return found;
}

async function index(source, tree, signal) {
  const input = await start(source);
  try {
    let at = 0;
    let shared = {};
    let own = {};
    for (;;) {
      signal.throwIfAborted();
      const block = await input.take(BLOCK);
      at += block.length;
      // 末尾是两块空的；没有的也认
      if (block.length === 0 && at > 0) return;
      if (block.length < BLOCK) throw broken();
      if (block.every((byte) => byte === 0)) return;
      if (!sound(block)) throw broken();
      const type = String.fromCharCode(block[156] || 48);
      const known = { ...shared, ...own };
      const size = known.size ? Number(known.size) : number(block, 124, 12);
      const padded = Math.ceil(size / BLOCK) * BLOCK;
      if (!(size >= 0)) throw broken();
      if ("xgLK".includes(type)) {
        if (size > NOTE_MAX) throw broken();
        const note = (await input.take(padded)).subarray(0, size);
        at += padded;
        if (note.length < size) throw broken();
        if (type === "g") shared = { ...shared, ...notes(note) };
        else if (type === "x") own = { ...own, ...notes(note) };
        else own[type === "L" ? "path" : "linkpath"] = field(note, 0, size);
        continue;
      }
      // 稀疏文件：只存着有内容的几段。`size` 是存着的有多长，`whole` 是读出来有多长
      let [sparse, whole] = [undefined, size];
      if (type === "S") {
        sparse = spans(block, 386, 4);
        whole = number(block, 483, 12);
        // 头里放不下的接着写在后面几块里
        for (let more = block[482]; more; ) {
          const rest = await input.take(BLOCK);
          at += rest.length;
          if (rest.length < BLOCK || sparse.length > SPANS_MAX) throw broken();
          sparse.push(...spans(rest, 0, 21));
          more = rest[504];
        }
      } else if (known["GNU.sparse.map"]) {
        sparse = paired(known["GNU.sparse.map"].toString("latin1").split(","));
        whole = Number(known["GNU.sparse.size"]);
      } else if (known["GNU.sparse.major"]) {
        // 有哪几段写在内容开头，取的时候再读
        sparse = [];
        whole = Number(known["GNU.sparse.realsize"]);
      }
      if (!(whole >= 0)) throw broken();
      const ustar = block.toString("latin1", 257, 263) === "ustar\0";
      const prefix = ustar ? field(block, 345, 155) : Buffer.alloc(0);
      const short = field(block, 0, 100);
      const path = text(known["GNU.sparse.name"] ?? known.path ?? (prefix.length ? Buffer.concat([prefix, Buffer.from("/"), short]) : short));
      const node = {
        offset: at,
        size: whole,
        ...(sparse ? { sparse: { spans: sparse, kept: size, inside: Boolean(known["GNU.sparse.major"]) } } : {}),
        mtime: Math.round((known.mtime ? Number(known.mtime) : number(block, 136, 12)) * 1000) || 0,
        mode: number(block, 100, 8) & 0o7777,
      };
      const link = () => text(known.linkpath ?? field(block, 157, 100));
      if (type === "5" || (type === "0" && path.endsWith("/"))) tree.put(path, { ...node, dir: true });
      else if (type === "2") tree.put(path, { ...node, link: link() });
      // 硬链接：从压缩包的根算起，和指向的是同一个文件
      else if (type === "1") tree.put(path, { ...node, link: link().replace(/^\/+/, ""), hard: true });
      else if ("07S".includes(type)) tree.put(path, node);
      // 设备、管道没有内容，不列
      own = {};
      // 链接、目录的长度有的写着，后面没有内容
      const body = "1256".includes(type) && !known.size ? 0 : padded;
      await input.skip(body, signal);
      at += body;
    }
  } finally {
    await input.close();
  }
}

function* zeros(length) {
  for (let left = length; left > 0; left -= ZEROS.length) yield ZEROS.subarray(0, left);
}

/** 稀疏文件：存着的几段照位置放，中间是 0。 */
async function* spread(input, { size, sparse }) {
  let at = 0;
  let left = sparse.kept;
  for (const [from, length] of sparse.inside ? await written(input) : sparse.spans) {
    left -= length;
    if (!(from >= at && length >= 0 && from + length <= size && left >= 0)) throw broken();
    yield* zeros(from - at);
    yield* input.chunks(length);
    at = from + length;
  }
  yield* zeros(size - at);
}

async function* read(source, node, { signal, passed } = {}) {
  const input = await start(source);
  try {
    await input.skip(node.offset, signal, passed);
    yield* node.sparse ? spread(input, node) : input.chunks(node.size);
  } finally {
    await input.close();
  }
}

module.exports = { index, is, read };
