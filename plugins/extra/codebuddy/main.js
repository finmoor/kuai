// CodeBuddy Code（https://www.codebuddy.ai/cli）的 agent 实现：Node.js 写的插件，不依赖别的包。
//
// 收发在 kuai.js 里；各条消息带什么见 plugins/docs/session.md、screen.md。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const { Books, search, unwatch } = require("./jsonl.js");
const { codes, fail, run, serve } = require("./kuai.js");
const { reader, title } = require("./records.js");
const sessions = require("./sessions.js");
const { view } = require("./view.js");

const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
// 统一的权限模式 → `--permission-mode` 的值
const MODES = { supervised: "default", edits: "acceptEdits", auto: "auto", plan: "plan", full: "bypassPermissions" };
/** 问到的版本用这么久（毫秒）：几个终端一起恢复时只问一次，程序更新了也看得到 */
const FRESH = 60_000;

/** 各个终端里的这一次运行：`at.session` → {run, cwd, argv, env, pid, started, conversation, …} */
const runs = new Map();
/** 读过的记录 */
const books = new Books(reader);

/** `at` 说的那次运行。没收到过它的 `session.open`（这个进程重起过）、已经换成下一次的：回「过期」，kuaid 会重新打开。 */
function running(at) {
  const found = runs.get(at.session);
  if (found?.run !== at.run) throw fail("没有这个会话", { code: codes.STALE, en: "No such session" });
  return found;
}

let asked = { at: 0, version: null };

/** 装着的是哪一版。先回手上的，不等：问一次要几秒，问到了下一次 `locate` 带上。没问到的下次再问。 */
function programVersion() {
  if (Date.now() - asked.at >= FRESH) {
    asked = { ...asked, at: Date.now() };
    run("codebuddy", ["--version"]).then(
      ({ stdout }) => {
        asked.version = /\d+\.\d+\.\d+/.exec(stdout)?.[0] ?? null;
      },
      () => {
        asked.version = null;
      },
    );
  }
  return asked.version ? { version: asked.version } : {};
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
    if (!conversation) throw fail("没有会话号", { code: codes.BAD_PARAMS, en: "No conversation ID" });
    argv.push("--resume", conversation);
  } else if (ask.conversation || !ask.runner) {
    // 会话号自己定：定了号才认得出是哪次运行。在运行环境里而没给号的，命令里已经写着接哪个对话
    conversation = ask.conversation || crypto.randomUUID();
    argv.push("--session-id", conversation);
  }
  const refused = [];
  for (const [option, value] of Object.entries(ask.options ?? {})) {
    if (value === null || value === "") continue;
    if (option === "model") argv.push("--model", String(value));
    else if (option === "effort" && EFFORTS.includes(value)) argv.push("--effort", String(value));
    else if (option === "mode" && MODES[value]) argv.push("--permission-mode", MODES[value]);
    else refused.push({ option, why: "不认得这个选项", why_en: "Unknown option" });
  }
  return {
    argv,
    with_prompt: { argv: [...argv, "--", "{prompt}"] },
    env: {},
    ...(conversation ? { conversation } : {}),
    ready_ms: 60000,
    refused,
    ...(ask.runner ? { mounts: mounts(ask.ctx ?? {}) } : {}),
  };
}

/** 带进运行环境的：配置目录，登录、设置、会话都在里面。 */
function mounts(ctx) {
  const dir = path.resolve(sessions.configDir(ctx.env));
  fs.mkdirSync(dir, { recursive: true });
  return [{ path: dir, mode: "rw", kind: "config" }];
}

/** 能选的模型、思考深度、权限模式：模型在 `codebuddy --help` 里 `--model` 的说明中列着。 */
async function caps({ ctx }, { signal }) {
  let settings = {};
  try {
    settings = JSON.parse(fs.readFileSync(path.join(sessions.configDir(ctx.env), "settings.json"), "utf8"));
  } catch {
    // 没有设置文件
  }
  const { stdout } = await run("codebuddy", ["--help"], { signal, timeout: 60_000, env: ctx.env });
  const listed = /Currently supported:\s*\(([^)]*)\)/.exec(stdout)?.[1] ?? "";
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
    const old = known?.run === number ? known : {};
    runs.set(session, {
      ...old,
      run: number,
      cwd: params.ctx?.cwd || old.cwd || "",
      argv: params.argv?.length ? params.argv : (old.argv ?? []),
      env: { ...old.env, ...params.ctx?.env },
      pid: params.pid || old.pid || 0,
      started: params.started || old.started || 0,
      conversation: params.conversation ?? old.conversation ?? null,
    });
    return {};
  },

  // 预设用的是哪一套配置：休眠、归档以后照它找记录
  "config.resolve": ({ ctx }) => ({ origin: { config_dir: sessions.configDir(ctx.env), cwd: ctx.cwd } }),

  launch: (ask) => plan(ask, false),
  resume: (ask) => plan(ask, true),

  // 这次运行连着哪个对话
  locate({ at }) {
    const now = running(at);
    const found = sessions.locate(now);
    if (!found) return { state: "pending", ...programVersion() };
    now.file = found.file;
    return {
      state: "bound",
      conversation: found.id,
      records: { file: found.file, dir: sessions.sessionDir(now.cwd, now.env) },
      sure: found.sure,
      ...programVersion(),
    };
  },

  "records.read"(ask) {
    // 运行中的：locate 认出的那个文件，指定了会话号、还没说第一句话的还没有；没在跑的：照引用找
    const now = ask.at ? running(ask.at) : null;
    if (now) now.file ||= sessions.locate(now)?.file ?? "";
    return books.read(now ? now.file : fileOf(ask.ref), ask);
  },

  // 一个目录下的对话，最近的在前。没说过话的（空文件、只运行过命令）不列
  "sessions.list"({ ctx, after, limit }) {
    const dir = sessions.sessionDir(ctx.cwd, ctx.env);
    const all = sessions.list(dir);
    const page = [];
    let from = Number(after ?? 0) || 0;
    // 说没说过话要读文件才知道：凑够一页就停，下一页从这里接着
    for (; from < all.length && page.length < (limit > 0 ? limit : 50); from++) {
      const { file, id, cwd, updated, size } = all[from];
      const name = size > 0 ? title(file) : "";
      if (name === "") continue;
      page.push({ ref: { program: ctx.program, conversation: id, origin: { cwd: cwd || ctx.cwd }, records: { file, dir } }, title: name, updated });
    }
    return { sessions: page, ...(from < all.length ? { next: String(from) } : {}) };
  },

  // 在存着的全部对话里找字
  "sessions.search"(ask) {
    return search(ask, sessions.everything(ask.ctxs), reader, ({ file, id, cwd, config }) => ({
      ref: { program: ask.ctxs[0].program, conversation: id, origin: { config_dir: config, cwd }, records: { file, dir: path.dirname(file) } },
      title: title(file),
    }));
  },

  // 转交给别家时：记录在哪个文件
  "handoff.path"(ask) {
    const file = fileOf(ask.ref);
    if (!file) throw fail("找不到这个对话的记录", { code: codes.MISSING, en: "The record of this conversation was not found" });
    return { path: file };
  },

  caps,

  // 一屏字 → 现在是哪种界面
  view(ask) {
    const seen = view(ask.screen);
    const now = runs.get(ask.at.session);
    if (now?.run === ask.at.run) {
      // 只看输入框那一屏：屏幕上新出现「新开了对话」，从这时起原来那个不算数了
      if (seen.screen === "input") {
        if (seen.rebind && !now.marked) {
          // 头一屏就带着的（这个插件重起过）：不知道是什么时候换的，从进程起来算
          now.fresh = now.viewed ? Date.now() : now.started || Date.now();
          now.file = "";
        }
        now.marked = Boolean(seen.rebind);
      }
      now.viewed = true;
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
