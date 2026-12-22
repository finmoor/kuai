// pi（https://pi.dev）的 agent 实现：Node.js 写的插件，不依赖别的包。
//
// 标准输入输出上一行一条 JSON-RPC 2.0；日志写标准错误输出。各条消息带什么见 ../../README.md。
"use strict";

const childProcess = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");

const { Book, said, title } = require("./records.js");
const sessions = require("./sessions.js");
const { marker, view } = require("./view.js");

const PROTOCOL = 4;
const NAME = "pi-agent";
const UNSUPPORTED = -32001;
const METHOD_NOT_FOUND = -32601;
const BAD_PARAMS = -32602;
const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
// 这个进程的记号：进程重起以后，记录的游标都不认
const BOOT = Date.now().toString(36);
// 在程序里换了对话时，照屏幕认是哪个：只在最近改过的这么多个里找
const CANDIDATES = 40;

/** 各个终端里的这一次运行：`at.session` → {cwd, argv, env, started, conversation, …} */
const runs = new Map();
/** 读过的记录：文件 → Book */
const books = new Map();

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

function book(file) {
  if (!books.has(file)) books.set(file, new Book(file));
  const found = books.get(file);
  found.refresh();
  return found;
}

/** 运行 `pi <参数>`，回它的输出；起不来、超时是空的。 */
function pi(args) {
  try {
    // Windows 上 pi 是 npm 的 .cmd，要经 shell 起
    return childProcess.execFileSync("pi", args, { encoding: "utf8", timeout: 20000, shell: process.platform === "win32", stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return "";
  }
}

let version;
function programVersion() {
  if (version === undefined) version = /\d+\.\d+\.\d+/.exec(pi(["--version"]))?.[0] ?? null;
  return version;
}

/** 一个对话引用指的那个文件。 */
function fileOf(reference) {
  const known = reference?.records?.file;
  if (known && fs.existsSync(known)) return known;
  const cwd = reference?.origin?.cwd ?? "";
  const dir = reference?.records?.dir || sessions.sessionDir(cwd);
  return sessions.byId(dir, reference?.conversation ?? "")?.file ?? "";
}

/** 启动、恢复的参数表。出的是参数表，不是一行命令：怎么加引号是 kuaid 的事。 */
function plan(ask, resume) {
  const argv = ask.ctx?.argv?.length ? [...ask.ctx.argv] : ["pi"];
  let conversation = null;
  if (resume) {
    const reference = ask.ref ?? {};
    const file = fileOf(reference);
    if (!file) throw fail(BAD_PARAMS, "找不到这个对话的记录");
    argv.push("--session", file);
    conversation = reference.conversation;
  } else {
    // 会话号自己定：说第一句话之前 pi 不写记录文件，定了号才认得出是哪次运行
    conversation = ask.conversation || crypto.randomUUID();
    argv.push("--session-id", conversation);
  }
  const refused = [];
  for (const [option, value] of Object.entries(ask.options ?? {})) {
    if (value === null || value === "") continue;
    if (option === "model") argv.push("--model", String(value));
    else if (option === "effort" && EFFORTS.includes(value)) argv.push("--thinking", String(value));
    else if (option === "mode") refused.push({ option, why: "pi 没有权限模式" });
    else refused.push({ option, why: "不认得这个选项" });
  }
  return {
    argv,
    with_prompt: { argv: [...argv, "--", "{prompt}"] },
    env: {},
    ...(conversation ? { conversation } : {}),
    stays: true,
    ready_ms: 60000,
    refused,
  };
}

/** 能选的模型、思考深度：`pi --list-models` 的表。 */
function caps() {
  let settings = {};
  try {
    settings = JSON.parse(fs.readFileSync(path.join(sessions.agentDir(), "settings.json"), "utf8"));
  } catch {
    // 没有设置文件
  }
  const models = [];
  for (const line of pi(["--list-models"]).split("\n").slice(1)) {
    const [provider, model, context, , thinking] = line.trim().split(/\s+/);
    if (!provider || !model) continue;
    models.push({
      id: `${provider}/${model}`,
      name: model,
      detail: `${provider} · ${context}`,
      efforts: thinking === "yes" ? EFFORTS : [],
      effort: thinking === "yes" ? (settings.defaultThinkingLevel ?? "") : "",
      default: provider === settings.defaultProvider && model === settings.defaultModel,
    });
  }
  // 干活时发的话排着，这一步做完交给模型
  return { models, modes: [], commands: [], steer: true };
}

// kuaid 问的：方法名 → 回答。抛出带 code 的错误就回错误。
const requests = {
  initialize() {
    return { protocol: PROTOCOL, lanes: { watch: 4, act: 2 }, screen: { styles: false } };
  },

  // 一个终端里起了 pi：记下这次运行（会话组、画面组各来一次）
  "session.open"(params) {
    const run = runs.get(params.at.session) ?? {};
    runs.set(params.at.session, {
      ...run,
      cwd: params.ctx?.cwd || run.cwd || "",
      argv: params.argv?.length ? params.argv : (run.argv ?? []),
      env: { ...run.env, ...params.ctx?.env },
      started: params.started || run.started || 0,
      conversation: params.conversation ?? run.conversation ?? null,
    });
    return {};
  },

  launch: (ask) => plan(ask, false),
  resume: (ask) => plan(ask, true),

  // 这次运行连着哪个对话
  locate(ask) {
    const run = runs.get(ask.at.session);
    if (!run) throw fail(UNSUPPORTED, "还没有 session.open");
    const found = sessions.locate(run);
    const version = programVersion();
    if (!found) return { state: "pending", ...(version ? { version } : {}) };
    run.file = found.file;
    return {
      state: "bound",
      conversation: found.id,
      records: { file: found.file, dir: sessions.sessionDir(run.cwd, run.argv, run.env) },
      by: found.by,
      sure: found.sure,
      ...(version ? { version } : {}),
    };
  },

  "records.read"(ask) {
    // 运行中的：locate 认出的那个文件；没在跑的：照引用找
    let file = ask.at ? runs.get(ask.at.session)?.file : fileOf(ask.ref);
    if (ask.at && !file) {
      // 指定了会话号、还没说第一句话：文件还没有
      const run = runs.get(ask.at.session);
      file = (run && sessions.locate(run)?.file) || "";
      if (run) run.file = file;
    }
    if (!file) return { state: "ok", gen: `${BOOT}-0`, items: [], tail: "0:0", head: "0", info: { turn: 0 } };
    const answer = book(file).answer(BOOT, ask);
    // 运行中的：盯着记录文件，变了告诉 kuaid
    return ask.at && watch(ask.at, file) ? { ...answer, watched: true } : answer;
  },

  // 一个目录下的对话，最近的在前
  "sessions.list"(ask) {
    const cwd = ask.ctx?.cwd ?? "";
    const dir = sessions.sessionDir(cwd, ask.ctx?.argv ?? [], ask.ctx?.env ?? {});
    const all = sessions.list(dir, cwd);
    const from = Number(ask.after ?? 0) || 0;
    const limit = ask.limit > 0 ? ask.limit : 50;
    const page = all.slice(from, from + limit);
    return {
      sessions: page.map((one) => ({
        ref: { program: ask.ctx?.program ?? "", conversation: one.id, origin: { cwd: one.cwd }, made_by: NAME, records: { file: one.file, dir } },
        title: title(one.file),
        updated: one.updated,
      })),
      ...(from + limit < all.length ? { next: String(from + limit) } : {}),
    };
  },

  // 转交给别家时：记录在哪个文件
  "handoff.path"(ask) {
    const file = fileOf(ask.ref);
    if (!file) throw fail(BAD_PARAMS, "找不到这个对话的记录");
    return { path: file };
  },

  caps,

  // 一屏字 → 现在是哪种界面
  view(ask) {
    const seen = view(ask.screen);
    const run = runs.get(ask.at.session);
    if (run) {
      if (seen.ask?.kind === "dialog" && /^Resume Session/i.test(seen.ask.title ?? "")) run.picking = true;
      // 只看输入框那一屏：开着面板时记号还在屏幕上，关了不算新出现的
      if (seen.screen === "input") {
        const mark = seen.rebind ? marker(ask.screen) : null;
        // 屏幕上新出现「新开了对话」「换到了别的对话」、换了一种、或刚从恢复会话的面板出来：从这时起原来
        // 那个不算数了
        if (mark && (!run.marked || mark.kind !== run.kind || (mark.kind === "resumed" && run.picking))) {
          // 头一屏就带着的（这个插件重起过）：不知道是什么时候换的，从进程起来算
          const since = run.viewed ? Date.now() : run.started || Date.now();
          if (mark.kind === "fresh") {
            [run.fresh, run.switched, run.guess, run.file] = [since, 0, "", ""];
          } else {
            const dir = sessions.sessionDir(run.cwd, run.argv, run.env);
            const found = sessions.shown(sessions.list(dir, run.cwd).slice(0, CANDIDATES), mark.above, (file) => said(file, 3));
            [run.fresh, run.switched, run.guess] = [0, since, found?.file ?? ""];
            if (found) run.file = found.file;
          }
        }
        [run.marked, run.kind, run.picking] = [Boolean(mark), mark?.kind, false];
      }
      run.viewed = true;
    }
    return seen;
  },
};

// kuaid 发的通知
const notifications = {
  ping(params) {
    send({ method: "pong", params: { n: params.n } });
  },
  "session.close"(params) {
    runs.delete(params.at.session);
    unwatch(params.at.session);
  },
};

if (require.main === module) {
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
      notifications[method]?.(params);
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

module.exports = { plan, requests };
