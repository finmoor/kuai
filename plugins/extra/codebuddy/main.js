// CodeBuddy Code（https://www.codebuddy.ai/cli）的 agent 实现：Node.js 写的插件，不依赖别的包。
//
// 收发在 kuai.js 里；各条消息带什么见 plugins/docs/session.md、screen.md。
"use strict";

const childProcess = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const { Book, emptyAnswer, unwatch, watch } = require("./kit.js");
const { codes, fail, serve } = require("./kuai.js");
const { digest, title } = require("./records.js");
const sessions = require("./sessions.js");
const { view } = require("./view.js");

const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
// 统一的权限模式 → `--permission-mode` 的值
const MODES = { supervised: "default", edits: "acceptEdits", auto: "auto", plan: "plan", full: "bypassPermissions" };
// 这个进程的记号：进程重起以后，记录的游标都不认
const BOOT = Date.now().toString(36);

/** 各个终端里的这一次运行：`at.session` → {run, cwd, argv, env, pid, started, conversation, …} */
const runs = new Map();
/** 读过的记录：文件 → Book */
const books = new Map();

/** `at` 说的那次运行。没收到过它的 `session.open`（这个进程重起过）、已经换成下一次的：回「过期」，kuaid 会重新打开。 */
function running(at) {
  const run = runs.get(at.session);
  if (run?.run !== at.run) throw fail("没有这个会话", { code: codes.STALE });
  return run;
}

function book(file) {
  if (!books.has(file)) books.set(file, new Book(file, digest));
  const found = books.get(file);
  found.refresh();
  return found;
}

/** 运行 `codebuddy <参数>`，回它的输出；起不来、超时是空的。`set` 是预设里另设的变量。 */
function codebuddy(args, set = {}) {
  try {
    // Windows 上是 npm 的 .cmd，要经 shell 起；参数都是写死的，不用加引号
    const env = { ...process.env, ...set };
    return childProcess.execSync(`codebuddy ${args}`, { env, encoding: "utf8", timeout: 20000, windowsHide: true, stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return "";
  }
}

let version;
function programVersion() {
  if (version === undefined) version = /\d+\.\d+\.\d+/.exec(codebuddy("--version"))?.[0] ?? null;
  return version;
}

/** 一个对话引用指的那个文件。 */
function fileOf(reference) {
  const known = reference?.records?.file;
  if (known && fs.existsSync(known)) return known;
  const { cwd = "", config_dir: config } = reference?.origin ?? {};
  const dir = reference?.records?.dir || sessions.sessionDir(cwd, { CODEBUDDY_CONFIG_DIR: config });
  return sessions.byId(dir, reference?.conversation ?? "")?.file ?? "";
}

/** 启动、恢复的参数表。出的是参数表，不是一行命令：怎么加引号是 kuaid 的事。 */
function plan(ask, resume) {
  const argv = ask.ctx?.argv?.length ? [...ask.ctx.argv] : ["codebuddy"];
  let conversation;
  if (resume) {
    conversation = ask.ref?.conversation;
    if (!conversation) throw fail("没有会话号", { code: codes.BAD_PARAMS });
    argv.push("--resume", conversation);
  } else {
    // 会话号自己定：定了号才认得出是哪次运行
    conversation = ask.conversation || crypto.randomUUID();
    argv.push("--session-id", conversation);
  }
  const refused = [];
  for (const [option, value] of Object.entries(ask.options ?? {})) {
    if (value === null || value === "") continue;
    if (option === "model") argv.push("--model", String(value));
    else if (option === "effort" && EFFORTS.includes(value)) argv.push("--effort", String(value));
    else if (option === "mode" && MODES[value]) argv.push("--permission-mode", MODES[value]);
    else refused.push({ option, why: "不认得这个选项" });
  }
  return {
    argv,
    with_prompt: { argv: [...argv, "--", "{prompt}"] },
    env: {},
    conversation,
    ready_ms: 60000,
    refused,
  };
}

/** 能选的模型、思考深度、权限模式：模型在 `codebuddy --help` 里 `--model` 的说明中列着。 */
function caps(ask) {
  const env = ask.ctx?.env ?? {};
  let settings = {};
  try {
    settings = JSON.parse(fs.readFileSync(path.join(sessions.configDir(env), "settings.json"), "utf8"));
  } catch {
    // 没有设置文件
  }
  const listed = /Currently supported:\s*\(([^)]*)\)/.exec(codebuddy("--help", env))?.[1] ?? "";
  const ids = listed.split(",").map((id) => id.trim()).filter(Boolean);
  // 设置里的那个不在说明里列着的也算
  if (typeof settings.model === "string" && settings.model && !ids.includes(settings.model)) ids.unshift(settings.model);
  return {
    // 各个模型有哪几档只在程序的面板里看得到：列通用的五档，没有的换的时候报没有
    models: ids.map((id) => ({ id, name: id, efforts: EFFORTS, default: id === settings.model })),
    modes: Object.keys(MODES).map((id) => ({ id, ...(id === "supervised" ? { default: true } : {}) })),
    commands: [],
    // 干活时发的话排着，这一轮做完才交给模型
    steer: false,
  };
}

const requests = {
  // 一个终端里起了 CodeBuddy：记下这次运行（会话组、画面组各来一次）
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
      pid: params.pid || run.pid || 0,
      started: params.started || run.started || 0,
      conversation: params.conversation ?? run.conversation ?? null,
    });
    return {};
  },

  // 预设用的是哪一套配置：休眠、归档以后照它找记录
  "config.resolve": ({ ctx }) => ({ origin: { config_dir: sessions.configDir(ctx.env), cwd: ctx.cwd } }),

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
      records: { file: found.file, dir: sessions.sessionDir(run.cwd, run.env) },
      sure: found.sure,
      ...(version ? { version } : {}),
    };
  },

  "records.read"(ask) {
    // 运行中的：locate 认出的那个文件，指定了会话号、还没说第一句话的还没有；没在跑的：照引用找
    const run = ask.at ? running(ask.at) : null;
    if (run) run.file ||= sessions.locate(run)?.file ?? "";
    const file = run ? run.file : fileOf(ask.ref);
    if (!file) return emptyAnswer(BOOT);
    const answer = book(file).answer(BOOT, ask);
    // 运行中的：盯着记录文件，变了告诉 kuaid
    return ask.at && watch(ask.at, file) ? { ...answer, watched: true } : answer;
  },

  // 一个目录下的对话，最近的在前。没说过话的（空文件、只运行过命令）不列
  "sessions.list"(ask) {
    const cwd = ask.ctx?.cwd ?? "";
    const dir = sessions.sessionDir(cwd, ask.ctx?.env ?? {});
    const all = sessions
      .list(dir)
      .map((one) => ({ ...one, title: one.size > 0 ? title(one.file) : "" }))
      .filter((one) => one.title !== "");
    const from = Number(ask.after ?? 0) || 0;
    const limit = ask.limit > 0 ? ask.limit : 50;
    return {
      sessions: all.slice(from, from + limit).map((one) => ({
        ref: { program: ask.ctx?.program ?? "", conversation: one.id, origin: { cwd: one.cwd || cwd }, records: { file: one.file, dir } },
        title: one.title,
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
      // 只看输入框那一屏：屏幕上新出现「新开了对话」，从这时起原来那个不算数了
      if (seen.screen === "input") {
        if (seen.rebind && !run.marked) {
          // 头一屏就带着的（这个插件重起过）：不知道是什么时候换的，从进程起来算
          run.fresh = run.viewed ? Date.now() : run.started || Date.now();
          run.file = "";
        }
        run.marked = Boolean(seen.rebind);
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

module.exports = { notifications, plan, requests };
