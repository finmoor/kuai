// node --test plugins/extra/archive/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const zlib = require("node:zlib");

const { codes } = require("./kuai.js");
const { Tree, text } = require("./tree.js");
const tar = require("./tar.js");
const zip = require("./zip.js");

const never = new AbortController().signal;

/** 写成临时文件，读成一棵树，交给 `use`。 */
async function reading(format, bytes, use) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "archive-"));
  const source = path.join(dir, "a");
  fs.writeFileSync(source, bytes);
  try {
    const tree = new Tree();
    await format.index(source, tree, never);
    const read = async (name) => {
      const parts = [];
      for await (const part of format.read(source, tree.find(name))) parts.push(part);
      return Buffer.concat(parts).toString();
    };
    await use({ tree, read, names: (at = "/") => [...tree.find(at).children.keys()] });
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
}

const u16 = (n) => Buffer.from([n & 255, (n >> 8) & 255]);
const u32 = (n) => Buffer.concat([u16(n & 0xffff), u16(n >>> 16)]);

/** 一份 zip：`{name, data, stored, flags, mode, extra}`。 */
function zipped(files, comment = "") {
  const bodies = [];
  const listed = [];
  let at = 0;
  for (const { name, data = "", stored, flags = 0, mode = 0, extra = Buffer.alloc(0) } of files) {
    const raw = Buffer.from(data);
    const body = stored ? raw : zlib.deflateRawSync(raw);
    const [method, bytes] = [u16(stored ? 0 : 8), Buffer.from(name)];
    // 2020-05-06 07:08:10
    const time = Buffer.concat([u16((7 << 11) | (8 << 5) | 5), u16((40 << 9) | (5 << 5) | 6)]);
    const shared = Buffer.concat([u16(flags), method, time, u32(0), u32(body.length), u32(raw.length), u16(bytes.length)]);
    const local = Buffer.concat([Buffer.from("PK\u0003\u0004"), u16(20), shared, u16(0), bytes, body]);
    listed.push(
      Buffer.concat([Buffer.from("PK\u0001\u0002"), u16(20), u16(20), shared, u16(extra.length), u16(0), u16(0), u16(0), u32((mode << 16) >>> 0), u32(at), bytes, extra]),
    );
    bodies.push(local);
    at += local.length;
  }
  const directory = Buffer.concat(listed);
  const count = u16(files.length);
  const end = [Buffer.from("PK\u0005\u0006"), u16(0), u16(0), count, count, u32(directory.length), u32(at), u16(comment.length), Buffer.from(comment)];
  return Buffer.concat([...bodies, directory, ...end]);
}

/** tar 里的一项。 */
function entry(name, { type = "0", data = "", link = "", size } = {}) {
  const block = Buffer.alloc(512);
  const body = Buffer.from(data);
  Buffer.from(name).copy(block, 0);
  block.write("0000644\0", 100);
  block.write(`${(size ?? body.length).toString(8).padStart(11, "0")}\0`, 124);
  block.write(`${(1588748890).toString(8).padStart(11, "0")}\0`, 136);
  block.write(type, 156);
  Buffer.from(link).copy(block, 157);
  block.write("ustar\u000000", 257);
  block.write("        ", 148);
  const sum = block.reduce((sum, byte) => sum + byte, 0);
  block.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148);
  return Buffer.concat([block, body, Buffer.alloc((512 - (body.length % 512)) % 512)]);
}

const END = Buffer.alloc(1024);

test("zip：压过的、没压的、没单独写着的目录、注释", () =>
  reading(zip, zipped([{ name: "src/main.rs", data: "fn main() {}" }, { name: "说明.txt", data: "你好", stored: true }, { name: "empty/" }], "a comment"), async ({ tree, read, names }) => {
    assert.deepEqual(names(), ["src", "说明.txt", "empty"]);
    assert.deepEqual(names("/empty"), []);
    assert.equal(await read("/src/main.rs"), "fn main() {}");
    assert.equal(await read("/说明.txt"), "你好");
    assert.equal(tree.find("/说明.txt").mtime, new Date(2020, 4, 6, 7, 8, 10).getTime());
    assert.equal(tree.find("/没有"), undefined);
  }));

test("zip：前面多出来一段的（自解压）照样读", () =>
  reading(zip, Buffer.concat([Buffer.from("#!/bin/sh\n"), zipped([{ name: "a", data: "1" }])]), async ({ read }) => assert.equal(await read("/a"), "1")));

test("zip：链接跟过去，指到外面的不跟", () => {
  const link = 0o120777;
  const files = [
    { name: "lib/a.so.1", data: "elf" },
    { name: "lib/a.so", data: "a.so.1", mode: link },
    { name: "up", data: "../../etc/passwd", mode: link },
    { name: "root", data: "/etc/passwd", mode: link },
    { name: "loop", data: "loop", mode: link },
    { name: "dir", data: "lib", mode: link },
  ];
  return reading(zip, zipped(files), async ({ tree, read, names }) => {
    assert.equal(await read("/lib/a.so"), "elf");
    assert.deepEqual(names("/dir"), ["a.so.1", "a.so"]);
    for (const out of ["/up", "/root", "/loop"]) assert.equal(tree.find(out), undefined, out);
    assert.equal(tree.find("/lib/a.so", false).link, "a.so.1");
  });
});

test("名字：走到外面的不要，国标的认得出，\\ 当分隔", () => {
  const files = [{ name: "../evil" }, { name: "a/../../evil" }, { name: "/abs.txt" }, { name: "./b.txt" }, { name: "c\\d.txt" }, { name: "e\n" }];
  assert.equal(text(Buffer.from([0xd6, 0xd0, 0xce, 0xc4])), "中文");
  return reading(zip, zipped(files), async ({ names }) => {
    assert.deepEqual(names(), ["abs.txt", "b.txt", "c"]);
    assert.deepEqual(names("/c"), ["d.txt"]);
  });
});

test("zip：加密的、不认的压缩方法读到时才报，坏的打开就报", async () => {
  await reading(zip, zipped([{ name: "a", data: "1", flags: 1 }]), async ({ read, names }) => {
    assert.deepEqual(names(), ["a"]);
    await assert.rejects(read("/a"), { code: codes.LOCKED });
  });
  await assert.rejects(reading(zip, Buffer.from("PK\u0003\u0004 nothing here at all, sorry"), () => {}), { code: codes.BROKEN });
});

test("tar：压没压过都一样，长名字、链接、硬链接", async () => {
  const long = `${"很长的目录/".repeat(20)}x.txt`;
  const pax = (key, value) => {
    const body = ` ${key}=${value}\n`;
    let length = Buffer.byteLength(body);
    while (String(length).length + Buffer.byteLength(body) !== length) length = String(length).length + Buffer.byteLength(body);
    return `${length}${body}`;
  };
  const bytes = Buffer.concat([
    entry("a/", { type: "5" }),
    entry("a/1.txt", { data: "one" }),
    entry("././@LongLink", { type: "L", data: `${long}\0` }),
    entry("short", { data: "long name" }),
    entry("PaxHeader", { type: "x", data: pax("path", "a/pax.txt") + pax("mtime", "1588748890.5") }),
    entry("other", { data: "from pax" }),
    entry("a/link", { type: "2", link: "1.txt" }),
    entry("hard", { type: "1", link: "a/1.txt" }),
    entry("dev", { type: "3" }),
    END,
  ]);
  for (const packed of [bytes, zlib.gzipSync(bytes)]) {
    await reading(tar, packed, async ({ tree, read, names }) => {
      assert.deepEqual(names(), ["a", "很长的目录", "hard"]);
      assert.deepEqual(names("/a"), ["1.txt", "pax.txt", "link"]);
      assert.equal(await read(`/${long}`), "long name");
      assert.equal(await read("/a/pax.txt"), "from pax");
      assert.equal(await read("/a/link"), "one");
      assert.equal(await read("/hard"), "one");
      assert.equal(tree.find("/a/pax.txt").mtime, 1588748890500);
      assert.equal(tree.find("/a/1.txt").mode, 0o644);
    });
  }
});

test("tar：不是 tar 的、截断的报坏了", async () => {
  await assert.rejects(reading(tar, Buffer.alloc(600, "x"), () => {}), { code: codes.BROKEN });
  await assert.rejects(reading(tar, Buffer.alloc(0), () => {}), { code: codes.BROKEN });
  const packed = zlib.gzipSync(Buffer.concat([entry("a", { data: "1".repeat(9000) }), END]));
  await assert.rejects(reading(tar, packed.subarray(0, 60), () => {}), { code: "Z_BUF_ERROR" });
});
