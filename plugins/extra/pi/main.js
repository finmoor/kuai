// pi（https://pi.dev）的 agent 实现：Node.js 写的插件，不依赖别的包。
//
// 收发在 kuai.js 里；各条消息带什么见 plugins/docs/session.md、screen.md。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");

const { Books, search, unwatch } = require("./jsonl.js");
const { codes, fail, run, serve } = require("./kuai.js");
const { image, reader, said, title } = require("./records.js");
const sessions = require("./sessions.js");
const { marker, view } = require("./view.js");

const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
// 在程序里换了对话时，照屏幕认是哪个：只在最近改过的这么多个里找
const CANDIDATES = 40;
/** 问到的版本用这么久（毫秒）：几个终端一起恢复时只问一次，程序更新了也看得到 */
const FRESH = 60_000;

/** 各个终端里的这一次运行：`at.session` → {run, cwd, argv, env, started, conversation, …} */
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

/** 装着的 pi 是哪一版。先回手上的，不等：问一次要一两秒，问到了下一次 `locate` 带上。没问到的下次再问。 */
function programVersion() {
  if (Date.now() - asked.at >= FRESH) {
    asked = { ...asked, at: Date.now() };
    run("pi", ["--version"]).then(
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

function lost() {
  return fail("找不到这个对话的记录", { code: codes.MISSING, en: "The record of this conversation was not found" });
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
    if (!file) throw lost();
    argv.push("--session", file);
    conversation = reference.conversation;
  } else if (ask.conversation || !ask.runner) {
    // 会话号自己定：说第一句话之前 pi 不写记录文件，定了号才认得出是哪次运行。在运行环境里而没给号的，命令里已经
    // 写着接哪个对话
    conversation = ask.conversation || crypto.randomUUID();
    argv.push("--session-id", conversation);
  }
  const refused = [];
  for (const [option, value] of Object.entries(ask.options ?? {})) {
    if (value === null || value === "") continue;
    if (option === "model") argv.push("--model", String(value));
    else if (option === "effort" && EFFORTS.includes(value)) argv.push("--thinking", String(value));
    else if (option === "mode") refused.push({ option, why: "pi 没有权限模式", why_en: "pi has no permission modes" });
    else refused.push({ option, why: "不认得这个选项", why_en: "Unknown option" });
  }
  return {
    argv,
    with_prompt: { argv: [...argv, "--", "{prompt}"] },
    env: {},
    ...(conversation ? { conversation } : {}),
    ready_ms: 60000,
    refused,
    ...(ask.runner ? { mounts: mounts(ask.ctx ?? {}, argv) } : {}),
  };
}

/** 带进运行环境的：配置目录（登录、设置、会话），和另放在别处的会话目录。 */
function mounts(ctx, argv) {
  const dirs = [sessions.agentDir(ctx.env), sessions.movedTo(ctx.cwd ?? "", argv, ctx.env)].filter(Boolean);
  for (const dir of dirs) fs.mkdirSync(dir, { recursive: true });
  return dirs.map((dir) => ({ path: dir, mode: "rw", kind: "config" }));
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

/** 问一句时关掉的：会话、工具、MCP、扩展、技能、模板、主题、说明文件、项目里的设置 */
const BARE = ["--no-session", "--no-tools", "--no-mcp", "--no-extensions", "--no-skills", "--no-prompt-templates", "--no-themes", "--no-context-files", "--no-approve"];

/** 问一句、答一句。提示词从标准输入给。 */
async function oneshot({ ctx, prompt, model }, { signal }) {
  const args = ["-p", ...BARE, "--thinking", "low", "--system-prompt", "You answer a single request. Reply with the answer only.", ...(model ? ["--model", model] : [])];
  // 比 kuaid 的时限（5 分钟）早一点
  const { code, stdout, stderr } = await run("pi", args, { signal, timeout: 290_000, cwd: ctx.cwd, env: ctx.env, input: prompt });
  if (code === 0) return { text: stdout.trim() };
  const said = stderr.trim();
  const kind = /No API key|No models available/.test(said) ? codes.LOGIN : /usage limit|rate limit|quota/i.test(said) ? codes.LIMIT : codes.OTHER;
  throw fail(said.split("\n")[0] || `pi 退出码 ${code}`, { code: kind, ...(said ? {} : { en: `pi exited with code ${code}` }) });
}

/** 能选的模型、思考深度：各套配置登录的不一样。 */
async function caps({ ctx }, { signal }) {
  // 它自己最多等网络 15 秒
  const { code, stdout, stderr } = await run("pi", ["--list-models"], { signal, timeout: 60_000, env: ctx.env });
  const models = modelsOf(stdout, sessions.settings("", ctx.env));
  if (models.length === 0 && code !== 0 && stderr.trim()) throw fail(stderr.trim().split("\n").at(-1));
  if (models.length === 0) throw fail("pi 没有可用的模型，请先登录", { code: codes.LOGIN, en: "pi has no models available. Log in first" });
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
    const old = known?.run === number ? known : {};
    runs.set(session, {
      ...old,
      run: number,
      cwd: params.ctx?.cwd || old.cwd || "",
      argv: params.argv?.length ? params.argv : (old.argv ?? []),
      env: { ...old.env, ...params.ctx?.env },
      started: params.started || old.started || 0,
      conversation: params.conversation ?? old.conversation ?? null,
    });
    return {};
  },

  // 预设用的是哪一套配置、会话另放在哪：休眠、归档以后照它找记录
  "config.resolve"({ ctx }) {
    const dir = sessions.movedTo(ctx.cwd, ctx.argv, ctx.env);
    return { origin: { config_dir: sessions.agentDir(ctx.env), cwd: ctx.cwd }, ...(dir ? { records: { dir } } : {}) };
  },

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
      records: { file: found.file, dir: sessions.sessionDir(now.cwd, now.argv, now.env) },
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

  // 对话里的一张图
  async "records.image"(ask) {
    const file = ask.at ? running(ask.at).file : fileOf(ask.ref);
    const found = file ? await image(file, ask.id) : null;
    if (!found) throw fail("找不到这张图", { code: codes.MISSING, en: "Image not found" });
    return found;
  },

  // 一个目录下的对话，最近的在前
  async "sessions.list"({ ctx, after, limit }) {
    const dir = sessions.sessionDir(ctx.cwd, ctx.argv, ctx.env);
    const all = sessions.list(dir, ctx.cwd);
    const from = Number(after ?? 0) || 0;
    const to = from + (limit > 0 ? limit : 50);
    const page = all.slice(from, to).map(async ({ file, id, cwd, updated }) => ({
      ref: { program: ctx.program, conversation: id, origin: { cwd }, records: { file, dir } },
      title: await title(file),
      updated,
    }));
    return { sessions: await Promise.all(page), ...(to < all.length ? { next: String(to) } : {}) };
  },

  // 在存着的全部对话里找字
  "sessions.search"(ask) {
    return search(ask, sessions.everything(ask.ctxs), reader, async ({ file, dir, config }) => {
      const head = sessions.header(file);
      if (!head) return null;
      return {
        ref: { program: ask.ctxs[0].program, conversation: head.id, origin: { config_dir: config, cwd: head.cwd }, records: { file, dir } },
        title: await title(file),
      };
    });
  },

  // 转交给别家时：记录在哪个文件
  "handoff.path"(ask) {
    const file = fileOf(ask.ref);
    if (!file) throw lost();
    return { path: file };
  },

  caps,
  oneshot,

  // 一屏字 → 现在是哪种界面
  view(ask) {
    const seen = view(ask.screen);
    const now = runs.get(ask.at.session);
    if (now?.run === ask.at.run) {
      if (seen.ask?.kind === "dialog" && /^Resume Session/i.test(seen.ask.title ?? "")) now.picking = true;
      // 只看输入框那一屏：开着面板时记号还在屏幕上，关了不算新出现的
      if (seen.screen === "input") {
        const mark = seen.rebind ? marker(ask.screen) : null;
        // 屏幕上新出现「新开了对话」「换到了别的对话」、换了一种、或刚从恢复会话的面板出来：从这时起原来
        // 那个不算数了
        if (mark && (!now.marked || mark.kind !== now.kind || (mark.kind === "resumed" && now.picking))) {
          // 头一屏就带着的（这个插件重起过）：不知道是什么时候换的，从进程起来算
          const since = now.viewed ? Date.now() : now.started || Date.now();
          if (mark.kind === "fresh") {
            [now.fresh, now.switched, now.guess, now.file] = [since, 0, "", ""];
          } else {
            const dir = sessions.sessionDir(now.cwd, now.argv, now.env);
            const found = sessions.shown(sessions.list(dir, now.cwd).slice(0, CANDIDATES), mark.above, (file) => said(file, 3));
            [now.fresh, now.switched, now.guess] = [0, since, found?.file ?? ""];
            if (found) now.file = found.file;
          }
        }
        [now.marked, now.kind, now.picking] = [Boolean(mark), mark?.kind, false];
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

module.exports = { modelsOf, notifications, plan, requests };
