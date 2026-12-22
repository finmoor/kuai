// 压缩包当目录看：打开时把里面有什么读成一棵树，列目录、问情况都照它答；要读哪个文件才解哪个。
"use strict";

const fs = require("node:fs/promises");

const { codes, fail, serve } = require("./kuai.js");
const { Tree } = require("./tree.js");
const tar = require("./tar.js");
const zip = require("./zip.js");

/** 开着的：kuaid 起的 `key` → {source, tree, read} */
const opened = new Map();

const missing = () => fail("不存在", { code: codes.MISSING, en: "Not found" });

/** 系统、zlib 报的错写成给人看的。 */
function said(err) {
  if (err.code === "EACCES" || err.code === "EPERM") return fail("没有权限", { code: codes.DENIED, en: "Permission denied" });
  if (err.code === "ENOENT") return missing();
  // zlib 的错误码都是 Z_ 开头
  if (String(err.code).startsWith("Z_")) return fail(err.message, { code: codes.BROKEN });
  return err;
}

function at(key) {
  const found = opened.get(key);
  if (!found) throw fail("压缩包没有打开", { code: codes.STALE, en: "The archive is not open" });
  return found;
}

/** 一项写成协议的样子。链接照它指向的写；指向的不在压缩包里的当成空文件。 */
function entry(tree, node) {
  const real = tree.real(node);
  return {
    name: node.name,
    dir: Boolean(real?.children),
    link: node.link !== undefined && !node.hard,
    size: real?.size ?? 0,
    mtime: (real ?? node).mtime,
    mode: (real ?? node).mode,
  };
}

async function open({ key, source }, { signal }) {
  const tree = new Tree();
  try {
    const head = Buffer.alloc(4);
    const file = await fs.open(source);
    try {
      await file.read(head, 0, 4, 0);
    } finally {
      await file.close();
    }
    // 照内容认，不看扩展名：叫 .tar 的多半也有压过的
    const format = zip.is(head) ? zip : tar;
    await format.index(source, tree, signal);
    opened.set(key, { source, tree, read: format.read });
  } catch (err) {
    throw said(err);
  }
  return { root: "/", can: [] };
}

function list({ key, path }) {
  const { tree } = at(key);
  const dir = tree.find(path);
  if (!dir?.children) throw missing();
  const names = [...dir.children.values()].sort((a, b) => (a.name < b.name ? -1 : 1));
  return { entries: names.map((node) => entry(tree, node)) };
}

function stat({ key, path }) {
  const { tree } = at(key);
  const node = tree.find(path, false);
  if (!node) throw missing();
  return entry(tree, node);
}

/** 解一个文件，边解边写进 `to`，最多写 `limit` 个字节。 */
async function get({ key, path, to, limit }, { signal }) {
  const { source, tree, read } = at(key);
  const node = tree.find(path);
  if (!node || node.children) throw missing();
  const out = await fs.open(to, "w");
  let left = limit;
  try {
    for await (const chunk of read(source, node)) {
      signal.throwIfAborted();
      await out.appendFile(chunk.subarray(0, left));
      left -= Math.min(left, chunk.length);
      if (left === 0) break;
    }
  } catch (err) {
    throw said(err);
  } finally {
    await out.close();
  }
  if (left > 0 && limit - left < node.size) throw fail("内容不全", { code: codes.BROKEN, en: "The content is incomplete" });
}

serve(
  { "files.open": open, "files.list": list, "files.stat": stat, "files.get": get },
  { on: { "files.close": ({ key }) => void opened.delete(key) } },
);
