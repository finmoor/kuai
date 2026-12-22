// 触发器：收到一个 HTTP 请求就叫任务运行。只听 127.0.0.1，要带口令；有任务挂着才开端口。
"use strict";

const crypto = require("node:crypto");
const http = require("node:http");

const { codes, fail, fired, serve, settings } = require("./kuai.js");

/** 挂着的任务：`key` → 路径 */
const watching = new Map();
/** 开着的端口：没开是 null，正在开的是那个 Promise */
let listening = null;

const clean = (path) => path.trim().replace(/^\/+|\/+$/g, "");
const digest = (text) => crypto.createHash("sha256").update(text).digest();

/** 口令对不对。比摘要：花的时间看不出对了几个字。 */
function allowed(request) {
  const given = /^Bearer (.+)$/i.exec(request.headers.authorization ?? "")?.[1] ?? "";
  return crypto.timingSafeEqual(digest(given), digest(settings.token));
}

function answer(request, response) {
  // 内容用不上，收完丢掉
  request.resume();
  const reply = (status, body) => {
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(`${JSON.stringify(body)}\n`);
  };
  if (!allowed(request)) return reply(401, { error: "unauthorized" });
  const { pathname } = new URL(request.url, "http://localhost");
  let path;
  try {
    path = clean(decodeURIComponent(pathname));
  } catch {
    return reply(400, { error: "bad path" });
  }
  const keys = [...watching].filter(([, wanted]) => wanted === path).map(([key]) => key);
  if (keys.length === 0) return reply(404, { error: "no such path" });
  for (const key of keys) fired(key, `${request.method} /${path}`);
  reply(202, { ok: true });
}

function listen() {
  listening ??= new Promise((resolve, reject) => {
    const server = http.createServer(answer);
    server.once("error", (err) => {
      listening = null;
      const used = err.code === "EADDRINUSE";
      reject(fail(used ? `端口 ${settings.port} 已被占用` : `无法监听端口 ${settings.port}：${err.message}`, { en: used ? `Port ${settings.port} is in use` : `Cannot listen on port ${settings.port}: ${err.message}` }));
    });
    server.listen(settings.port, "127.0.0.1", () => resolve(server));
  });
  return listening;
}

serve({
  async "trigger.watch"({ key, params }) {
    if (!settings.token) {
      throw fail("请先设置口令：kuai plugin config http-trigger token=<口令>", { code: codes.BAD_PARAMS, en: "Set the token first: kuai plugin config http-trigger token=<token>" });
    }
    await listen();
    watching.set(key, clean(params.path));
  },
  async "trigger.unwatch"({ key }) {
    watching.delete(key);
    if (watching.size > 0 || !listening) return;
    const server = await listening;
    listening = null;
    server.close();
  },
});
