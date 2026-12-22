// 读 zip：照末尾的目录认里面有什么（带 zip64），解「不压缩」「deflate」两种。
"use strict";

const { createReadStream } = require("node:fs");
const fs = require("node:fs/promises");
const { pipeline } = require("node:stream");
const zlib = require("node:zlib");

const { codes, fail } = require("./kuai.js");
const { text } = require("./tree.js");

/** 链接指向哪写在内容里，比这长的不是链接。 */
const LINK_MAX = 4096;

const broken = () => fail("不是 zip 或文件不全", { code: codes.BROKEN, en: "Not a zip file, or incomplete" });

/** 开头是不是 zip：有文件的，或空的。 */
const is = (head) => ["PK\u0003\u0004", "PK\u0005\u0006", "PK\u0007\u0008"].includes(head.toString("latin1", 0, 4));

async function bytes(file, at, length) {
  const buffer = Buffer.alloc(length);
  const { bytesRead } = at < 0 ? { bytesRead: -1 } : await file.read(buffer, 0, length, at);
  if (bytesRead !== length) throw broken();
  return buffer;
}

/** 末尾的那张目录在哪：`{at, size, shift}`。`shift` 是 zip 前面多出来的字节（自解压的程序）。 */
async function directory(file) {
  const { size } = await file.stat();
  // 最后是一段最长 65535 字节的注释
  const from = Math.max(0, size - 65557);
  const tail = await bytes(file, from, size - from);
  const end = tail.lastIndexOf("PK\u0005\u0006", tail.length - 22, "latin1");
  if (end < 0) throw broken();
  const found = { size: tail.readUInt32LE(end + 12), at: tail.readUInt32LE(end + 16) };
  if (found.size !== 0xffffffff && found.at !== 0xffffffff && tail.readUInt16LE(end + 10) !== 0xffff) {
    const shift = from + end - found.size - found.at;
    if (shift < 0) throw broken();
    return { ...found, at: found.at + shift, shift };
  }
  const locator = await bytes(file, from + end - 20, 20);
  if (locator.toString("latin1", 0, 4) !== "PK\u0006\u0007") throw broken();
  const stated = Number(locator.readBigUInt64LE(8));
  // 前面多出来一段的不在写着的位置，在这一块的紧前面
  for (const where of [stated, from + end - 76]) {
    const record = await bytes(file, where, 56).catch(() => null);
    if (record?.toString("latin1", 0, 4) !== "PK\u0006\u0006") continue;
    const shift = where - stated;
    return { size: Number(record.readBigUInt64LE(40)), at: Number(record.readBigUInt64LE(48)) + shift, shift };
  }
  throw broken();
}

/** 末尾有没有那张目录：前面多出来一段的（自解压、`#!` 开头的）只看开头认不出。 */
async function ends(source) {
  const file = await fs.open(source);
  try {
    await directory(file);
    return true;
  } catch (err) {
    if (err.code === codes.BROKEN) return false;
    throw err;
  } finally {
    await file.close();
  }
}

/** 附加的一段段：编号 → 内容。 */
function extras(buffer) {
  const found = new Map();
  for (let at = 0; at + 4 <= buffer.length; at += 4 + buffer.readUInt16LE(at + 2)) {
    found.set(buffer.readUInt16LE(at), buffer.subarray(at + 4, at + 4 + buffer.readUInt16LE(at + 2)));
  }
  return found;
}

/** DOS 的日期、时间：不带时区，照本机的算。 */
const dos = (date, time) =>
  new Date((date >> 9) + 1980, ((date >> 5) & 15) - 1, date & 31, time >> 11, (time >> 5) & 63, (time & 31) * 2).getTime();

async function index(source, tree, signal) {
  const file = await fs.open(source);
  try {
    const { at: start, size, shift } = await directory(file);
    const all = await bytes(file, start, size);
    for (let at = 0; at + 46 <= all.length; ) {
      signal.throwIfAborted();
      if (all.toString("latin1", at, at + 4) !== "PK\u0001\u0002") throw broken();
      const flags = all.readUInt16LE(at + 8);
      const [nameSize, extraSize, commentSize] = [28, 30, 32].map((offset) => all.readUInt16LE(at + offset));
      const raw = all.subarray(at + 46, at + 46 + nameSize);
      const extra = extras(all.subarray(at + 46 + nameSize, at + 46 + nameSize + extraSize));
      const node = {
        method: all.readUInt16LE(at + 10),
        locked: Boolean(flags & 1),
        packed: all.readUInt32LE(at + 20),
        size: all.readUInt32LE(at + 24),
        offset: all.readUInt32LE(at + 42),
        mtime: dos(all.readUInt16LE(at + 14), all.readUInt16LE(at + 12)) || 0,
        // 高 16 位是权限，Unix 上压的才有
        mode: (all.readUInt32LE(at + 38) >>> 16) & 0o7777,
      };
      // zip64：放不下的几样照先后写在这里
      const wide = extra.get(1);
      let read = 0;
      for (const what of ["size", "packed", "offset"]) {
        if (node[what] !== 0xffffffff) continue;
        if (!wide || wide.length < read + 8) throw broken();
        node[what] = Number(wide.readBigUInt64LE(read));
        read += 8;
      }
      node.offset += shift;
      const time = extra.get(0x5455);
      if (time?.length >= 5 && time[0] & 1) node.mtime = time.readInt32LE(1) * 1000;
      // 有的单独带着 UTF-8 的名字
      const named = extra.get(0x7075);
      let name = text(named?.length > 5 ? named.subarray(5) : raw);
      // Windows 上有的程序拿 \ 当分隔
      if (!name.includes("/")) name = name.replaceAll("\\", "/");
      const kind = all.readUInt32LE(at + 38) >>> 28;
      if (kind === 0o12 && !node.locked && [0, 8].includes(node.method) && node.size <= LINK_MAX) {
        const parts = [];
        for await (const part of chunks(file, source, node)) parts.push(part);
        node.link = text(Buffer.concat(parts));
      }
      tree.put(name, { ...node, dir: name.endsWith("/") });
      at += 46 + nameSize + extraSize + commentSize;
    }
  } finally {
    await file.close();
  }
}

async function* chunks(file, source, node) {
  if (node.locked) throw fail("加了密", { code: codes.LOCKED, en: "Encrypted" });
  if (node.method !== 0 && node.method !== 8) {
    throw fail(`不支持这种压缩方法（${node.method}）`, { code: codes.UNSUPPORTED, en: `Unsupported compression method (${node.method})` });
  }
  if (node.packed === 0) return;
  const head = await bytes(file, node.offset, 30);
  if (head.toString("latin1", 0, 4) !== "PK\u0003\u0004") throw broken();
  const start = node.offset + 30 + head.readUInt16LE(26) + head.readUInt16LE(28);
  const raw = createReadStream(source, { start, end: start + node.packed - 1 });
  yield* node.method === 0 ? raw : pipeline(raw, zlib.createInflateRaw(), () => {});
}

async function* read(source, node) {
  const file = await fs.open(source);
  try {
    yield* chunks(file, source, node);
  } finally {
    await file.close();
  }
}

module.exports = { ends, index, is, read };
