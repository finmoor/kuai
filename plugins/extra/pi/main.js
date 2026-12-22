// pi（https://pi.dev）的 agent 实现：Node.js 写的插件，不依赖别的包。
//
// 收发在 kuai.js 里；各条消息带什么见 plugins/docs/session.md、screen.md。
"use strict";

const childProcess = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const { codes, dirty, fail, serve } = require("./kuai.js");
const { Book, image, said, title } = require("./records.js");
const sessions = require("./sessions.js");
const { marker, view } = require("./view.js");

const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
// 这个进程的记号：进程重起以后，记录的游标都不认
const BOOT = Date.now().toString(36);
// 在程序里换了对话时，照屏幕认是哪个：只在最近改过的这么多个里找
const CANDIDATES = 40;

/** 各个终端里的这一次运行：`at.session` → {run, cwd, argv, env, started, conversation, …} */
const runs = new Map();
/** 读过的记录：文件 → Book */
const books = new Map();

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
      if (changed === null || String(changed).startsWith(name)) dirty(entry.at);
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

/** `at` 说的那次运行。没收到过它的 `session.open`（这个进程重起过）、已经换成下一次的：回「过期」，kuaid 会重新打开。 */
function running(at) {
  const run = runs.get(at.session);
  if (run?.run !== at.run) throw fail("没有这个会话", { code: codes.STALE });
  return run;
}

function book(file) {
  if (!books.has(file)) books.set(file, new Book(file));
  const found = books.get(file);
  found.refresh();
  return found;
}

/** 运行 `pi <参数>`，回它的输出；起不来、超时是空的。`set` 是预设里另设的变量。 */
function pi(args, set = {}) {
  try {
    // Windows 上 pi 是 npm 的 .cmd，要经 shell 起；参数都是写死的，不用加引号
    const env = { ...process.env, ...set };
    return childProcess.execSync(`pi ${args}`, { env, encoding: "utf8", timeout: 20000, windowsHide: true, stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return "";
  }
}

let version;
function programVersion() {
  if (version === undefined) version = /\d+\.\d+\.\d+/.exec(pi("--version"))?.[0] ?? null;
  return version;
}

/** 一个对话引用指的那个文件。 */
function fileOf(reference) {
  const known = reference?.records?.file;
  if (known && fs.existsSync(known)) return known;
  const { cwd = "", config_dir: config } = reference?.origin ?? {};
  const dir = reference?.records?.dir || sessions.sessionDir(cwd, [], { PI_CODING_AGENT_DIR: config });
  return sessions.byId(dir, reference?.conversation ?? "")?.file ?? "";
}

/** 启动、恢复的参数表。出的是参数表，不是一行命令：怎么加引号是 kuaid 的事。 */
function plan(ask, resume) {
  const argv = ask.ctx?.argv?.length ? [...ask.ctx.argv] : ["pi"];
  let conversation = null;
  if (resume) {
    const reference = ask.ref ?? {};
    const file = fileOf(reference);
    if (!file) throw fail("找不到这个对话的记录", { code: codes.BAD_PARAMS });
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
    ready_ms: 60000,
    refused,
  };
}

/** `pi --list-models` 打印的表里的各个模型。一个也没有时 pi 打印的是一段说明，不是表：回空的。 */
function modelsOf(text, settings) {
  const lines = text.split("\n").map((line) => line.trim().split(/\s+/));
  const head = lines.findIndex(([first, second]) => first === "provider" && second === "model");
  if (head < 0) return [];
  return lines
    .slice(head + 1)
    .filter((row) => row.length >= 5)
    .map(([provider, model, context, , thinking]) => ({
      id: `${provider}/${model}`,
      name: model,
      detail: `${provider} · ${context}`,
      efforts: thinking === "yes" ? EFFORTS : [],
      effort: thinking === "yes" ? (settings.defaultThinkingLevel ?? "") : "",
      default: provider === settings.defaultProvider && model === settings.defaultModel,
    }));
}

/** 能选的模型、思考深度：各套配置登录的不一样。 */
function caps(ask) {
  const env = ask.ctx?.env ?? {};
  let settings = {};
  try {
    settings = JSON.parse(fs.readFileSync(path.join(sessions.agentDir(env), "settings.json"), "utf8"));
  } catch {
    // 没有设置文件
  }
  const models = modelsOf(pi("--list-models", env), settings);
  if (models.length === 0) throw fail("pi 没有可用的模型，请先登录", { code: codes.LOGIN, en: "pi has no models available; sign in first" });
  // 干活时发的话排着，这一步做完交给模型
  return { models, modes: [], commands: [], steer: true };
}

// kuaid 问的：方法名 → 回答
const requests = {
  // 一个终端里起了 pi：记下这次运行（会话组、画面组各来一次）
  "session.open"(params) {
    const { session, run: number } = params.at;
    const known = runs.get(session);
    if (known?.run > number) return {};
    // 上一次运行留下的不要
    const run = known?.run === number ? known : {};
    runs.set(session, {
      ...run,
      run: number,
      cwd: params.ctx?.cwd || run.cwd || "",
      argv: params.argv?.length ? params.argv : (run.argv ?? []),
      env: { ...run.env, ...params.ctx?.env },
      started: params.started || run.started || 0,
      conversation: params.conversation ?? run.conversation ?? null,
    });
    return {};
  },

  // 预设用的是哪一套配置：休眠、归档以后照它找记录
  "config.resolve": ({ ctx }) => ({ origin: { config_dir: sessions.agentDir(ctx.env), cwd: ctx.cwd } }),

  launch: (ask) => plan(ask, false),
  resume: (ask) => plan(ask, true),

  // 这次运行连着哪个对话
  locate(ask) {
    const run = running(ask.at);
    const found = sessions.locate(run);
    const version = programVersion();
    if (!found) return { state: "pending", ...(version ? { version } : {}) };
    run.file = found.file;
    return {
      state: "bound",
      conversation: found.id,
      records: { file: found.file, dir: sessions.sessionDir(run.cwd, run.argv, run.env) },
      sure: found.sure,
      ...(version ? { version } : {}),
    };
  },

  "records.read"(ask) {
    // 运行中的：locate 认出的那个文件，指定了会话号、还没说第一句话的还没有；没在跑的：照引用找
    const run = ask.at ? running(ask.at) : null;
    if (run) run.file ||= sessions.locate(run)?.file ?? "";
    const file = run ? run.file : fileOf(ask.ref);
    if (!file) return { state: "ok", gen: `${BOOT}-0`, items: [], tail: "0:0", head: "0", info: { turn: 0 } };
    const answer = book(file).answer(BOOT, ask);
    // 运行中的：盯着记录文件，变了告诉 kuaid
    return ask.at && watch(ask.at, file) ? { ...answer, watched: true } : answer;
  },

  // 对话里的一张图
  "records.image"(ask) {
    const file = ask.at ? running(ask.at).file : fileOf(ask.ref);
    const found = file ? image(file, ask.id) : null;
    if (!found) throw fail("找不到这张图", { code: codes.BAD_PARAMS, en: "Image not found" });
    return found;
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
        ref: { program: ask.ctx?.program ?? "", conversation: one.id, origin: { cwd: one.cwd }, records: { file: one.file, dir } },
        title: title(one.file),
        updated: one.updated,
      })),
      ...(from + limit < all.length ? { next: String(from + limit) } : {}),
    };
  },

  // 转交给别家时：记录在哪个文件
  "handoff.path"(ask) {
    const file = fileOf(ask.ref);
    if (!file) throw fail("找不到这个对话的记录", { code: codes.BAD_PARAMS });
    return { path: file };
  },

  caps,

  // 一屏字 → 现在是哪种界面
  view(ask) {
    const seen = view(ask.screen);
    const run = runs.get(ask.at.session);
    if (run?.run === ask.at.run) {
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
  // 在同一个终端里退出再启动：上一次的这一条会在下一次的 `session.open` 之后才到
  "session.close"({ at }) {
    if (runs.get(at.session)?.run !== at.run) return;
    runs.delete(at.session);
    unwatch(at.session);
  },
};

if (require.main === module) serve(requests, { on: notifications });

module.exports = { modelsOf, notifications, plan, requests };
