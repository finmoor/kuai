// 触发器：收到一个 HTTP 请求就叫任务运行。只听 127.0.0.1，要带口令；有任务挂着才开端口。
"use strict";

const crypto = require("node:crypto");
const http = require("node:http");

const { codes, fail, fired, serve, settings } = require("./kuai.js");

/** 挂着的任务：`key` → 路径 */
const watching = new Map();
/** 各个任务最近一次报的时刻；还等着报的是要报的时刻 */
const last = new Map();
/** 同一个任务 5 秒内再报的 kuaid 不理：隔满了再报，最后来的那个请求才不会白来 */
const GAP = 5500;
/** 开着的端口：没开是 null，正在开的是那个 Promise */
let listening = null;

/** 路径里的几段，前后、中间多出来的 `/` 不算。 */
const clean = (path) => path.trim().split("/").filter(Boolean).join("/");
const digest = (bytes) => crypto.createHash("sha256").update(bytes).digest();

/** 口令对不对。比摘要：花的时间看不出对了几个字。 */
function allowed(request) {
  const given = /^Bearer (.+)$/i.exec(request.headers.authorization ?? "")?.[1] ?? "";
  // 请求头是一个字节一个字读进来的，中文口令要拼回原来的字节再比
  return crypto.timingSafeEqual(digest(Buffer.from(given, "latin1")), digest(Buffer.from(settings.token)));
}

/** 请求的路径；写得不对的是 null。 */
function pathOf(request) {
  try {
    return clean(decodeURIComponent(request.url.replace(/^https?:\/\/[^/?#]*/i, "").split(/[?#]/)[0]));
  } catch {
    return null;
  }
}

/** 报给 kuaid：太密的并成一次，等满了再报。 */
function report(key, summary) {
  const now = Date.now();
  const before = last.get(key) ?? 0;
  if (before > now) return;
  const at = Math.max(now, before + GAP);
  last.set(key, at);
  if (at === now) fired(key, summary);
  else setTimeout(() => watching.has(key) && fired(key, summary), at - now);
}

function answer(request, response) {
  // 内容用不上，收完丢掉
  request.resume();
  const reply = (status, body) => {
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(`${JSON.stringify(body)}\n`);
  };
  if (!allowed(request)) return reply(401, { error: "unauthorized" });
  const path = pathOf(request);
  if (path === null) return reply(400, { error: "bad path" });
  const keys = [...watching].filter(([, wanted]) => wanted === path).map(([key]) => key);
  if (keys.length === 0) return reply(404, { error: "no such path" });
  for (const key of keys) report(key, `${request.method} /${path}`);
  reply(202, { ok: true });
}

function listen(port) {
  listening ??= new Promise((resolve, reject) => {
    const server = http.createServer(answer);
    server.once("error", (err) => {
      listening = null;
      const [why, en] = { EADDRINUSE: ["已被占用", "is in use"], EACCES: ["不允许使用", "is not allowed"] }[err.code] ?? [`无法监听：${err.message}`, `cannot be used: ${err.message}`];
      reject(fail(`端口 ${port} ${why}`, { en: `Port ${port} ${en}` }));
    });
    server.listen(port, "127.0.0.1", () => resolve(server));
  });
  return listening;
}

serve({
  async "trigger.watch"({ key, params }) {
    const { token, port } = settings;
    if (!token) throw fail("请先在插件的设置中填写口令", { code: codes.BAD_PARAMS, en: "Set the token in the plugin's settings first" });
    if (!(Number.isInteger(port) && port >= 1 && port <= 65535)) {
      throw fail("插件设置中的端口应为 1～65535 的整数", { code: codes.BAD_PARAMS, en: "The port in the plugin's settings must be a whole number from 1 to 65535" });
    }
    await listen(port);
    watching.set(key, clean(params.path));
  },
  async "trigger.unwatch"({ key }) {
    watching.delete(key);
    last.delete(key);
    if (watching.size > 0 || !listening) return;
    const server = await listening;
    listening = null;
    server.close();
  },
});
