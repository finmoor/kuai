// 数改动：git 写的读成一个个文件，再按目录加起来。不碰协议。
"use strict";

const fs = require("node:fs/promises");
const path = require("node:path");

/** 一节里最多几个目录，别的合成一行 */
const ROWS = 10;
/** 没加进 git 的文件：最多数几个、多大的不读 */
const NEW_FILES = 2000;
const NEW_BYTES = 1 << 20;

/** `git diff --numstat -z` 写的 → `[{path, add, del}]`；二进制的行数是 0。改名的只写新的路径。 */
function numstat(text) {
  const parts = text.split("\0");
  const files = [];
  for (let at = 0; at < parts.length; at++) {
    const found = /^(\d+|-)\t(\d+|-)\t([^]*)$/.exec(parts[at]);
    if (!found) continue;
    let name = found[3];
    // 改名：这一段没有路径，后面两段是旧的、新的
    if (!name) name = parts[(at += 2)] ?? "";
    files.push({ path: name, add: Number(found[1]) || 0, del: Number(found[2]) || 0 });
  }
  return files;
}

/** 没加进 git 的几个文件各多少行；二进制的、太大的、数不过来的算 0 行。 */
async function untracked(root, names) {
  const lines = async (name) => {
    const file = path.join(root, name);
    try {
      const found = await fs.lstat(file);
      if (!found.isFile() || found.size > NEW_BYTES) return 0;
      const bytes = await fs.readFile(file);
      if (!bytes.length || bytes.includes(0)) return 0;
      let count = 0;
      for (const byte of bytes) if (byte === 10) count++;
      return bytes.at(-1) === 10 ? count : count + 1;
    } catch {
      return 0;
    }
  };
  const files = [];
  for (const [at, name] of names.entries()) {
    files.push({ path: name, add: at < NEW_FILES ? await lines(name) : 0, del: 0 });
  }
  return files;
}

/** 按目录（最多两层）加起来，改得多的在前；`rest` 是没列出来的几个目录。 */
function byFolder(files) {
  const folders = new Map();
  for (const file of files) {
    const name = file.path.split("/").slice(0, -1).slice(0, 2).join("/") || "/";
    const one = folders.get(name) ?? { name, files: 0, add: 0, del: 0 };
    one.files++;
    one.add += file.add;
    one.del += file.del;
    folders.set(name, one);
  }
  const all = [...folders.values()].sort((a, b) => b.add + b.del - a.add - a.del || a.name.localeCompare(b.name));
  if (all.length <= ROWS) return { shown: all, rest: null };
  const more = all.slice(ROWS - 1);
  return { shown: all.slice(0, ROWS - 1), rest: { folders: more.length, ...total(more) } };
}

function total(all) {
  const sum = { add: 0, del: 0 };
  for (const one of all) {
    sum.add += one.add;
    sum.del += one.del;
  }
  return sum;
}

module.exports = { byFolder, numstat, total, untracked };
