// CodeBuddy Code 把会话存在哪、哪个文件是这次运行的。
//
// - 配置目录是 `~/.codebuddy`（`CODEBUDDY_CONFIG_DIR` 另指）。会话在 `projects/<目录>/<会话号>.jsonl`，
//   `<目录>` 是工作目录把分隔符换成 `-`。`--session-id` 启动时马上建一个空文件；在程序里 `/clear` 另建一个。
// - `sessions/<进程号>.json` 登记着在跑的进程和它启动时的会话号（2.191 起；`/clear` 以后不更新）。
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { peek } = require("./jsonl.js");

// `/clear` 建新文件到屏幕上看到它，最多隔这么久（毫秒）
const FRESH_SLACK = 5000;

/** 配置目录。`env` 是开这个终端时另设的变量。 */
function configDir(env = {}) {
  return env.CODEBUDDY_CONFIG_DIR || process.env.CODEBUDDY_CONFIG_DIR || path.join(os.homedir(), ".codebuddy");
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
  const clean = (text) => path.resolve(text).replace(/[/\\]+$/, "");
  return process.platform === "win32" ? clean(a).toLowerCase() === clean(b).toLowerCase() : clean(a) === clean(b);
}

/** 目录名比对用：字母数字以外的连成一个 `-`，不分大小写。 */
function slug(text) {
  return text.replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-+|-+$/g, "").toLowerCase();
}

/** 各个会话文件的开头，写下就不变：文件 → {cwd, created} */
const heads = new Map();

/** 文件里记的工作目录、第一条是什么时候写的；空文件、读不出的是空的、0。 */
function header(file) {
  if (!heads.has(file)) {
    const first = peek(file, 64 * 1024).find((entry) => typeof entry.cwd === "string" || typeof entry.timestamp === "number");
    if (!first) return { cwd: "", created: 0 };
    heads.set(file, { cwd: first.cwd ?? "", created: Number(first.timestamp) || 0 });
  }
  return heads.get(file);
}

/** 一个会话文件。大小、什么时候改的要用时才去问：一个目录里可能有几千个。 */
class Session {
  constructor(dir, name) {
    this.file = path.join(dir, name);
    this.id = name.slice(0, -".jsonl".length);
  }

  get stat() {
    this.found ??= fs.statSync(this.file, { throwIfNoEntry: false }) ?? { size: 0, mtimeMs: 0, birthtimeMs: 0 };
    return this.found;
  }

  get cwd() {
    return header(this.file).cwd;
  }

  /** 空文件（指定了会话号、还没说话）：照文件建的时候算。 */
  get created() {
    return header(this.file).created || Math.round(this.stat.birthtimeMs);
  }

  get updated() {
    return Math.round(this.stat.mtimeMs);
  }

  get size() {
    return this.stat.size;
  }
}

/** `dir` 里的会话文件。 */
function files(dir) {
  try {
    return fs.readdirSync(dir).filter((name) => name.endsWith(".jsonl")).map((name) => new Session(dir, name));
  } catch {
    return [];
  }
}

const latest = (a, b) => b.updated - a.updated;
const newest = (a, b) => b.created - a.created;

/** 同 [`files`]，最近改的在前。 */
function list(dir) {
  return files(dir).sort(latest);
}

/** 几套配置（`ctxs`）存着的全部会话文件，各带着是哪套配置的（`config`）。几套存在同一处的只算一次。 */
function everything(ctxs) {
  const seen = new Set();
  return ctxs.flatMap(({ env }) => {
    const config = configDir(env);
    const root = path.join(config, "projects");
    let names;
    try {
      const real = fs.realpathSync.native(root);
      if (seen.has(real)) return [];
      seen.add(real);
      names = fs.readdirSync(root);
    } catch {
      // 没用过的
      return [];
    }
    return names.flatMap((name) => files(path.join(root, name))).map((one) => Object.assign(one, { config }));
  });
}

function byId(dir, id) {
  return files(dir).find((one) => one.id === id) ?? null;
}

/** 在 `cwd` 里运行的 CodeBuddy 把会话存在哪个目录；还没有是它该在的位置。 */
function sessionDir(cwd, env = {}) {
  const root = path.join(configDir(env), "projects");
  const want = slug(cwd);
  let names = [];
  try {
    names = fs.readdirSync(root);
  } catch {
    // 还没有会话
  }
  const found = names.filter((name) => slug(name) === want);
  // 名字对得上的有几个（符号不同的路径算成了同一个）：看里面记的工作目录
  const exact = found.length > 1 && found.find((name) => files(path.join(root, name)).some((one) => one.cwd && samePath(one.cwd, cwd)));
  return path.join(root, exact || (found[0] ?? cwd.replace(/[:]/g, "").replace(/[/\\]+/g, "-").replace(/^-/, "")));
}

/** `sessions/<进程号>.json` 里登记的会话号（进程启动时的那个）；没登记是空的。 */
function registered(pid, env = {}) {
  if (!pid) return "";
  try {
    const entry = JSON.parse(fs.readFileSync(path.join(configDir(env), "sessions", `${pid}.json`), "utf8"));
    const id = String(entry.sessionId ?? "");
    // 旧版本登记的是 `interactive-<进程号>`，不是会话号
    return id.startsWith("interactive-") ? "" : id;
  } catch {
    return "";
  }
}

/** 别的进程登记着的会话号。 */
function othersRegistered(pid, env = {}) {
  const dir = path.join(configDir(env), "sessions");
  const found = new Set();
  let names = [];
  try {
    names = fs.readdirSync(dir);
  } catch {
    // 没有在跑的
  }
  for (const name of names) {
    const other = Number(name.replace(/\.json$/, ""));
    if (!other || other === pid) continue;
    const id = registered(other, env);
    if (id) found.add(id);
  }
  return found;
}

/**
 * 一次运行连着哪个会话文件。`run`：{cwd, argv, env, pid, started（进程什么时候起的，毫秒）, conversation（Kuai
 * 启动时指定的会话号）, fresh（在程序里新开对话是什么时候，没有过是 0）}。回 {file, id, sure}，认不出是 null。
 */
function locate(run) {
  const dir = sessionDir(run.cwd, run.env);
  // 同一个目录里别的进程的不算
  const others = othersRegistered(run.pid, run.env);
  // 在运行环境里的登记的是里面的进程号，看着像别的进程
  if (run.conversation) others.delete(run.conversation);
  const all = files(dir).filter((one) => !others.has(one.id));
  if (run.fresh) {
    // 在程序里新开了对话（/clear）：马上建一个新文件，屏幕上看到时它已经建好了
    const after = all.filter((one) => one.created >= run.fresh - FRESH_SLACK).sort(newest);
    if (after.length > 0) return { file: after[0].file, id: after[0].id, sure: after.length === 1 };
  }
  const wanted = registered(run.pid, run.env) || run.conversation || flag(run.argv ?? [], "--session-id", "--resume", "-r");
  const named = wanted ? all.find((one) => one.id === wanted) : null;
  if (named) return { file: named.file, id: named.id, sure: true };
  // 指定了会话号、文件还没建
  if (wanted) return { file: "", id: wanted, sure: true };
  // 没登记的（旧版本）：进程起来以后建的
  const born = all.filter((one) => run.started > 0 && one.created >= run.started - 2000).sort(newest);
  if (born.length > 0) return { file: born[0].file, id: born[0].id, sure: born.length === 1 };
  // 接着原来的会话（-c）：进程起来以后改过的
  const touched = all.filter((one) => run.started > 0 && one.updated >= run.started).sort(latest);
  if (touched.length > 0) return { file: touched[0].file, id: touched[0].id, sure: touched.length === 1 };
  return null;
}

module.exports = { byId, configDir, everything, list, locate, sessionDir };
