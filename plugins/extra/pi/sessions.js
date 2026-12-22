// pi 把会话存在哪、哪个文件是这次运行的。
//
// - 默认在 `~/.pi/agent/sessions/--<目录>--/<时刻>_<会话号>.jsonl`，`<目录>` 是工作目录去掉开头的
//   分隔符、把 `/`、`\`、`:` 换成 `-`。`--session-dir <目录>` 时直接放在那个目录里。
// - 文件的第一行是 `{"type":"session","id":…,"cwd":…}`。说第一句话之前不写文件。
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

/** pi 的配置目录。`env` 是开这个终端时另设的变量。 */
function agentDir(env = {}) {
  return env.PI_CODING_AGENT_DIR || process.env.PI_CODING_AGENT_DIR || path.join(os.homedir(), ".pi", "agent");
}

/** 参数表里 `name` 后面的那个值；没有是 undefined。 */
function flag(argv, ...names) {
  for (let index = 0; index < argv.length - 1; index++) {
    if (names.includes(argv[index])) return argv[index + 1];
  }
  return undefined;
}

/** 在 `cwd` 里运行的 pi 把会话存在哪个目录。 */
function sessionDir(cwd, argv = [], env = {}) {
  const given = flag(argv, "--session-dir");
  if (given) return path.resolve(cwd, given);
  const name = cwd.replace(/^[/\\]/, "").replace(/[/\\:]/g, "-");
  return path.join(agentDir(env), "sessions", `--${name}--`);
}

function samePath(a, b) {
  const clean = (text) => path.resolve(text).replace(/[/\\]+$/, "");
  return process.platform === "win32" ? clean(a).toLowerCase() === clean(b).toLowerCase() : clean(a) === clean(b);
}

/** 文件开头的那一行（会话号、目录、什么时候建的）；不是会话文件是 null。 */
function header(file) {
  let handle;
  try {
    handle = fs.openSync(file, "r");
    const buffer = Buffer.alloc(4096);
    const read = fs.readSync(handle, buffer, 0, buffer.length, 0);
    const line = buffer.subarray(0, read).toString("utf8").split("\n")[0];
    const head = JSON.parse(line);
    if (head.type !== "session" || typeof head.id !== "string") return null;
    return { id: head.id, cwd: head.cwd ?? "", created: Date.parse(head.timestamp) || 0 };
  } catch {
    return null;
  } finally {
    if (handle !== undefined) fs.closeSync(handle);
  }
}

/** `dir` 里的会话文件，最近改的在前。`cwd` 给了的只要这个目录的（`--session-dir` 里各个目录的混在一起）。 */
function list(dir, cwd) {
  let names;
  try {
    names = fs.readdirSync(dir);
  } catch {
    return [];
  }
  const found = [];
  for (const name of names) {
    if (!name.endsWith(".jsonl")) continue;
    const file = path.join(dir, name);
    let stat;
    try {
      stat = fs.statSync(file);
    } catch {
      continue;
    }
    const head = header(file);
    if (!head || (cwd && head.cwd && !samePath(head.cwd, cwd))) continue;
    found.push({ file, ...head, updated: Math.round(stat.mtimeMs), size: stat.size });
  }
  return found.sort((a, b) => b.updated - a.updated);
}

/** 会话号是 `id` 的那个文件。 */
function byId(dir, id) {
  return list(dir).find((one) => one.id === id) ?? null;
}

/**
 * 一次运行连着哪个会话文件。`run`：{cwd, argv, env, started（进程什么时候起的，毫秒）, conversation（Kuai 启动时
 * 指定的会话号）, fresh（在程序里新开对话是什么时候，没有过是 0）}。回 {file, id, by, sure}，认不出是 null。
 */
function locate(run) {
  const dir = sessionDir(run.cwd, run.argv, run.env);
  const all = list(dir, run.cwd);
  if (run.switched) {
    // 在程序里换到了别的对话（/resume）：照屏幕上重画的那几句话认出来的；认不出的等它被写（说了下一句话）
    const guessed = run.guess && all.find((one) => samePath(one.file, run.guess));
    if (guessed) return { file: guessed.file, id: guessed.id, by: "match", sure: false };
    const after = all.filter((one) => one.updated >= run.switched);
    if (after.length === 0) return null;
    run.guess = after[0].file;
    return { file: after[0].file, id: after[0].id, by: "match", sure: after.length === 1 };
  }
  if (run.fresh) {
    // 在程序里新开了对话：说了第一句话才有文件
    const after = all.filter((one) => one.created >= run.fresh - 2000).sort((a, b) => b.created - a.created);
    return after.length > 0 ? { file: after[0].file, id: after[0].id, by: "match", sure: after.length === 1 } : null;
  }
  // 进程起来以后建的：在程序里新开过对话（/new）就换到新的那个
  const born = all.filter((one) => run.started > 0 && one.created >= run.started - 2000);
  const wanted = run.conversation || flag(run.argv, "--session-id", "--session");
  if (wanted) {
    const named = all.find((one) => one.id === wanted || one.id.startsWith(wanted) || samePath(one.file, path.resolve(run.cwd, wanted)));
    const newer = named && born.find((one) => one.created > named.created && one.updated > named.updated);
    if (newer) return { file: newer.file, id: newer.id, by: "match", sure: false };
    if (named) return { file: named.file, id: named.id, by: "launch", sure: true };
    // 指定了会话号、还没说话：文件还没有
    if (!flag(run.argv, "--session")) return { file: "", id: wanted, by: "launch", sure: true };
  }
  if (born.length > 0) return { file: born[0].file, id: born[0].id, by: "match", sure: born.length === 1 };
  // 接着原来的会话（-c、--resume）：进程起来以后改过的
  const touched = all.filter((one) => run.started > 0 && one.updated >= run.started);
  if (touched.length > 0) return { file: touched[0].file, id: touched[0].id, by: "match", sure: touched.length === 1 };
  return null;
}

/**
 * 屏幕上重画的是哪个对话：`rows` 是「Resumed session」上面的各行，`said(file)` 给一个对话里人最后说的几句。
 * 取最后一句离记号最近的那个；有两个一样近的认不出，回 null。
 */
function shown(all, rows, said) {
  const lines = rows.map((text) => text.trim()).filter((text) => text !== "");
  let best = null;
  let at = -1;
  let tie = false;
  for (const one of all) {
    let row = -1;
    for (const text of said(one.file)) {
      // 长的话折了行：屏幕上那一行是它的开头
      const fits = (line) => line === text || (line.length >= 20 && text.startsWith(line));
      row = Math.max(row, lines.findLastIndex(fits));
    }
    if (row < 0) continue;
    if (row > at) [best, at, tie] = [one, row, false];
    else if (row === at) tie = true;
  }
  return tie ? null : best;
}

module.exports = { agentDir, byId, flag, header, list, locate, sessionDir, shown };
