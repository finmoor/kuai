// node --test plugins/extra/archive/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const zlib = require("node:zlib");

const { stand } = require("../../sdk/stand.js");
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

// GNU tar 1.35 压的：tar -S --hole-detection=raw -cz [--format=posix --sparse-version=…] many.bin few.bin after.txt
const SPARSE = {
  "GNU 的写法": "H4sIAAAAAAACA+2cbW6CQBRFcSeuwPCGGWjX0RXQFFuTVhNL03b3Bf3jB68mNWjsPecPBp6Q3APEXJN5q5ffs8fFMhuRvKOMcbPtONgWZahiZslCKooY+/0hpFRk04fsAny8t/V6Os3Wq1X729yp42elc5CM7XyOw/vNmbej+cn2Y2V9zM7Vg3O24Fy9cOYLZz4689GZT858cuZLZ7505itnvhqeN8eOOXbMsWPmzDv5m5O/Ofmbk78d5z/Z9W+OB3M8mOPBHA/meOhuyp39+eANCqPy3jx3BkDZvxGDtP9ADNL+C2KQ9s+vLm3/iRik/ZfEIO2/IgZp/3fEIO3/nhiU/Rv9n7Z/+j9t//R/2v7p/7T90/9p+6f/0/ZP/6ftn/5P2z/9n7Z/+j9p/4H+T9s//Z+2f/o/bf/0f9r+6f+0/dP/afun/9P2T/+n7Z/+T9s//R/cHM3yiRDOZ958jr38x4n1P3KrUr6//oeVgfU/tgtG2N4KCX1Sf7pAf6LBL780Nc8RwD+mrRev3rF63jbrWfvVjnj9E+//fl2fg/e/xbzMphf5X/Lq7//rsvHPIwIAAAAAAAAAAAAAAAAAAAAAAAAAAHAT/ADqh0cyAHgAAA==",
  "pax 0.0": "H4sIAAAAAAACA+2czW7aQBSFveYpeAJn5t47P16wbldVN30ApzEtagKV7aikT19DF6UuBN00WCL3fBukDCNF59OMRkfiljcf6+37pr5r2u7moV4/lberdfG6uIEosv8cGH8yxVj44Ckwi+z+7n3iVMy3xQQ8dn3dDv9KYRMK83cfPpXd97rtmrJb/WwWkby4GaXDhfXjw+395vO3bsF+Rny4tFkuu6ZfHNvx1DfdYhA7o3hkBznJ6k3iqqjeFL2IelP2FT27KR3Z5B2J0+8iylm/S5ijflfkLPpdWVifxs6wPg2iQPo0SELSpzFcPaRPg3JM+jTYJdKnwZSiPg2W7PVpcMxRnwbnyuvT2B1kfRrCzunTkOCCPg1J3unTkMoHfRrDgtOnEZhEn0YIVOnTCIlFn0ao+AW3aPTV6Qz9cFUW4JW40JNP8f7jSEnG7z+KXMzdlO+/drPpn/veufUrpWu+mH37gt/+PWIw7Z8Qg2n/jBhM+xfEYNp/QAym/UfEYNp/Qgym/WfEYNp/hRgs+/fo/2z7R/9n2z/6P9v+0f/Z9o/+z7Z/9H+2/aP/s+0f/Z9t/+j/bPtH/2faP6H/s+0f/Z9t/+j/bPtH/2fbP/o/2/7R/9n2j/7Ptn/0f7b9o/+z7R/9H7g6mvUdQvh/ysP5T8vmxyVmAZyZ/+SIw/j3/0EC5j9Nwd+jj/bzn3jnJI+GIv0ZAEUvmf+Uj03RqapweiCOYMzHFFzoyGvOv0/Bjc+/iwnzP6bg63D14xQA8Hbp69X9qbV62Tdt2W8vebede/8598/7TyTi/p+CvX8cEQAAAAAAAAAAAAAAAAAAAAAAAACAq+UXQnkODwB4AAA=",
  "pax 0.1": "H4sIAAAAAAACA+2c227aQBCGfe2n4AGQ2ZnZky+4bXJVVar6AE7jtKgcIkxU2qev8bopcZtwEWKJzv9JCIv1IO9+7Ar9F1PMPlT767q6rbfNbFWtfxQ3i3V2XkyLt7Z7bxm+G8+UkSN2ItYePicKHLLJPhuBh2ZXbdtHyXTCbnL1/lPR3Ffbpi6axc963uqwJudwPLB+WN0sN5+/NXOhnOOToWpVz3//cnJhOh5cVfdzM23dTtnY2F1YU/ruwpO13UWkkrsLMmzT3cQc0+1kRdL95CWmAopW+PFb++9nx6mCrQupgr3nVMHRh1QhJnCqEA4+VYiNlCrER58qJJbEjw+cKqwY00/CGZcqbCCTKmxJLlW0L5MqnHA/bee4n7cL0k/cldLP3FPpDvOK+cj+i1lr62Mn691iWRftkweJ5z0JXt7/4jnYwf5vDXI2MWPu/+1ms3vpvlPjF0pTf1F79oHkn7AMqv0zlkG1f8EyqPZvsQyq/Tssg2r/Hsug2n/AMqj2H7EMqv2XWAbN/gn5n27/yP90+0f+p9s/8j/d/pH/6faP/E+3f+R/uv0j/9PtH/mfbv/I/1T7Z+R/uv0j/9PtH/mfbv/I/3T7R/6n2z/yP93+kf/p9o/8T7d/5H+6/SP/AxdHvb7FIrye4rj/x139/Q3af5zs/0Geh/0/XHs7+n+MAPu/+n/IwUnMn478aQDCw9Ygh/4f/S8nF/dM94+ydGymdvwGF+DE/v9n/4+zngQn9j8FZ4b9PyR49P8Yg6/t0Y9dAMD/y65aLJ8bq+529bbY7d/ybDv1/88YN/z/Zy3O/1Ho/GOLAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAF8UvIJ0SLwB4AAA=",
  "pax 1.0": "H4sIAAAAAAACA+2c3W7TQBCFfe2nyBM4O7Ozfxe5LVwhJMQDGNWFVPmp7CACT4/jdasoLY2ANGo655Mir9Yeyzsn47XOxVTTj/X2fVNfN203Xdarn9WX+ao4LabHiwzHnsOjIXEFOWJnrchunihYU0y2xRn43m3qtn+UQifMk3cfPlfdXd12TbWsb9ftjMqD2fmqnzUlx/3ZVb1sZvf/mJLT/rm2qRfd/Fcz80xiygK8VqppL9unQbWr+aKpiE2w6bRvgufr3wYOclD/4vqpiTln/bfr9ea5646dv1Aslabsc1+ykTgMxCQ/DDyJDINIiYcBGZZ8NTHHfDmJtfl68jbmAIpi+eGu4/3ZcY7gXt0cwd5zjuDoQ46wJnCOsBx8jrASKUdYH32OsDERPzxwjhBrzLgIZ1yOkEAmR0gilyP6n8kRzvK4bOd4XLcLdly4S3ZcuafkduuKb+1d1jVf1e59IOtPSINq/RlpUK2/RRpU6y9Ig2r9HdKgWn+PNKjWPyANqvWPSINq/RPSoFl/gv+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f6r1Z/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/wcujmZ1jST8P9V+/5eb5scLtH/5l/4vrp9C/5cz8Ff9X8Kj/i/jP6a05sn2L3Ynb0T/l9dc/0/2fznpm+BI/XNw5rD/y+6A/i/nqP/79i8pOTalRFSrKr71Wz+yAMDbZVPPF386V99smrbabF9ybzv2/W/Mo+9/EY/9/xwM+qNEAAAAAAAAAAAAAAAAAAAAAAAAAAAAuEh+A1lKjvQAeAAA",
};

test("tar：稀疏文件，没存的几段读出来是 0，后面的文件照样读得对", async () => {
  const many = Buffer.alloc(30 * 2048 + 700);
  for (let n = 0; n < 30; n += 1) many.write(`seg${String(n).padStart(2, "0")}`, n * 2048);
  many.write("end", many.length - 3);
  const few = Buffer.concat([Buffer.from("head"), Buffer.alloc(300_000), Buffer.from("tail")]);
  for (const [how, packed] of Object.entries(SPARSE)) {
    await reading(tar, Buffer.from(packed, "base64"), async ({ tree, read, names }) => {
      assert.deepEqual(names(), ["many.bin", "few.bin", "after.txt"], how);
      assert.deepEqual([tree.find("/many.bin").size, tree.find("/few.bin").size], [many.length, few.length], how);
      assert.ok((await read("/many.bin")) === many.toString() && (await read("/few.bin")) === few.toString(), how);
      assert.equal(await read("/after.txt"), "after", how);
    });
  }
});

test("链接套链接：一层翻一倍的也马上停下", async () => {
  const files = [entry("l0/", { type: "5" }), entry("l0/a", { data: "1" })];
  for (let n = 1; n <= 38; n += 1) files.push(entry(`l${n}`, { type: "2", link: `l${n - 1}/../l${n - 1}` }));
  await reading(tar, Buffer.concat([...files, END]), async ({ tree, read }) => {
    assert.equal(await read("/l5/a"), "1");
    const since = Date.now();
    assert.equal(tree.find("/l38/a"), undefined);
    for (const node of tree.root.children.values()) tree.real(node);
    assert.ok(Date.now() - since < 1000);
  });
});

test("经插件打开：自解压的 zip、末尾是 zip 的 tar 各认各的；大包报解到哪了，能停", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "archive-"));
  const one = stand([path.join(__dirname, "main.js")]);
  await one.hello();
  const by = { lang: "zh-CN", ask: "k1" };
  const open = async (key, bytes) => {
    const source = path.join(dir, key);
    fs.writeFileSync(source, bytes);
    assert.deepEqual((await one.call("files.open", { key, source, by })).result, { root: "/", can: [] }, key);
    return (await one.call("files.list", { key, path: "/" })).result.entries.map((found) => found.name);
  };
  const get = (key, file, limit) => one.call("files.get", { key, path: file, to: path.join(dir, "out"), limit, by });

  const inner = zipped([{ name: "in.txt", data: "里面的" }]);
  assert.deepEqual(await open("run.sh", Buffer.concat([Buffer.from("#!/bin/sh\nexit\n"), inner])), ["in.txt"]);
  assert.deepEqual((await get("run.sh", "/in.txt", 9)).result, {});
  assert.equal(fs.readFileSync(path.join(dir, "out"), "utf8"), "里面的");
  assert.deepEqual(await open("outer.tar", Buffer.concat([entry("last.zip", { data: inner }), END])), ["last.zip"]);

  // 前面有一个大的，解过去要一会儿
  const big = 160 << 20;
  const parts = [entry("big", { size: big }), Buffer.alloc(big), entry("small", { data: "小" }), END];
  assert.deepEqual(await open("big.tgz", zlib.gzipSync(Buffer.concat(parts), { level: 1 })), ["big", "small"]);
  assert.deepEqual((await get("big.tgz", "/small", 3)).result, {});
  const { params } = await one.next((message) => message.method === "host.progress");
  assert.deepEqual([params.ask, params.total, params.done >= 32 << 20], ["k1", big + 1024, true]);

  one.send({ id: "stop", method: "files.get", params: { key: "big.tgz", path: "/small", to: path.join(dir, "out"), limit: 3, by: { ask: "k2" } } });
  await one.next((message) => message.method === "host.progress" && message.params.ask === "k2");
  one.send({ method: "cancel", params: { id: "stop" } });
  assert.equal((await one.next((message) => message.id === "stop")).error.code, codes.CANCELLED);
  assert.equal(await one.end(), 0);
});

test("tar：不是 tar 的、截断的报坏了", async () => {
  await assert.rejects(reading(tar, Buffer.alloc(600, "x"), () => {}), { code: codes.BROKEN });
  await assert.rejects(reading(tar, Buffer.alloc(0), () => {}), { code: codes.BROKEN });
  const packed = zlib.gzipSync(Buffer.concat([entry("a", { data: "1".repeat(9000) }), END]));
  await assert.rejects(reading(tar, packed.subarray(0, 60), () => {}), { code: "Z_BUF_ERROR" });
});
