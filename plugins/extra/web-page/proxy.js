// 到上游的一段：只去填的那个网站，把它的网页、脚本、样式里的地址改好，Cookie 收着。
"use strict";

const http = require("node:http");
const https = require("node:https");
const zlib = require("node:zlib");

const { css, html, js, parse, up } = require("./rewrite.js");

/** 上游的东西都放在这一段下面 */
const ROOT = "/o";
/** 要改字的最大多少，再大的原样过 */
const BIG = 16 << 20;
/** 只在这一段连接上有意义的头，和要自己写的 */
const OWN = new Set([
  ...["connection", "keep-alive", "proxy-connection", "te", "trailer", "transfer-encoding", "upgrade"],
  ...["host", "origin", "referer", "cookie", "authorization", "accept-encoding"],
]);
/** 上游的这几样说的是它自己的地址，换了地方就不对了 */
const DROP = new Set([
  ...["connection", "keep-alive", "transfer-encoding", "upgrade", "set-cookie", "www-authenticate", "alt-svc"],
  ...["content-security-policy", "content-security-policy-report-only", "x-frame-options", "strict-transport-security"],
  ...["cross-origin-opener-policy", "cross-origin-embedder-policy", "cross-origin-resource-policy", "clear-site-data"],
]);

const UNPACK = { gzip: zlib.createGunzip, "x-gzip": zlib.createGunzip, br: zlib.createBrotliDecompress, deflate: zlib.createInflate };
const escape = (text) => text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

class Proxy {
  /**
   * `address` 是填的网址，`cookies` 是 [`Cookies`](cookies.js)，`changed()` 是它变了。`say(zh, en)` 挑一句给人看的。
   */
  constructor({ address, authorization = "", insecure = false, cookies, changed = () => {}, say = (zh) => zh }) {
    this.start = new URL(address);
    this.origin = this.start.origin;
    this.authorization = authorization;
    this.insecure = insecure;
    this.cookies = cookies;
    this.changed = changed;
    this.say = say;
  }

  /** 去上游的一次请求。路径写死接在它后面：`//别的网站/` 也还是去它那里。 */
  ask(req, path, more = {}) {
    const to = new URL(this.origin);
    const secure = to.protocol === "https:";
    const headers = Object.fromEntries(Object.entries(req.headers).filter(([name]) => !OWN.has(name) && !name.startsWith("sec-fetch-")));
    const cookie = this.cookies.header(path.split("?")[0]);
    Object.assign(headers, {
      host: to.host,
      "accept-encoding": "gzip, deflate, br",
      ...(req.headers.origin ? { origin: this.origin } : {}),
      ...(cookie ? { cookie } : {}),
      ...(this.authorization ? { authorization: this.authorization } : {}),
      ...more,
    });
    return (secure ? https : http).request({
      // IPv6 的地址写在方括号里
      hostname: to.hostname.replace(/^\[|\]$/g, ""),
      port: to.port || (secure ? 443 : 80),
      method: req.method,
      path,
      headers,
      rejectUnauthorized: !this.insecure,
    });
  }

  page(res, status, title, detail = "") {
    res.writeHead(status, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" });
    res.end(
      `<!doctype html><meta charset="utf-8"><meta name="color-scheme" content="light dark"><style>body{font:14px system-ui,sans-serif;display:grid;place-content:center;min-height:90vh;margin:0 24px;text-align:center}p{opacity:.7;margin:8px 0;word-break:break-all}</style><b>${escape(title)}</b><p>${escape(detail)}</p>`,
    );
  }

  /** 网页来的一个请求。 */
  serve(req, res) {
    const [path] = req.url.split("?");
    if (path === "/") {
      const { pathname, search, hash } = this.start;
      res.writeHead(302, { Location: `${ROOT.slice(1)}${pathname}${search}${hash}`, "Cache-Control": "no-store" });
      return res.end();
    }
    if (path === "/cookie" && req.method === "POST") return this.written(req, res);
    if (!req.url.startsWith(`${ROOT}/`)) return this.page(res, 404, this.say("无此页面", "Not found"));

    const inside = req.url.slice(ROOT.length);
    const out = this.ask(req, inside);
    res.on("close", () => out.destroy());
    out.on("error", (err) => {
      if (res.headersSent) return res.destroy();
      this.page(res, 502, this.say("无法打开网页", "Cannot open the page"), `${this.origin} · ${err.code ?? err.message}`);
    });
    out.on("response", (reply) => this.reply(reply, inside, res));
    req.pipe(out);
  }

  /** 网页的脚本写了 `document.cookie`。 */
  written(req, res) {
    let text = "";
    req.setEncoding("latin1").on("data", (some) => {
      if (text.length < 8192) text += some;
    });
    req.on("end", () => {
      this.cookies.take(text, "/", { secure: this.origin.startsWith("https:"), script: true });
      this.changed();
      res.writeHead(204).end();
    });
  }

  reply(reply, path, res) {
    const plain = path.split("?")[0];
    const lines = reply.headers["set-cookie"] ?? [];
    for (const line of lines) this.cookies.take(line, plain, { secure: this.origin.startsWith("https:") });
    if (lines.length) this.changed();

    const headers = Object.fromEntries(Object.entries(reply.headers).filter(([name]) => !DROP.has(name)));
    if (headers.location) {
      const to = parse(headers.location, this.origin + path);
      // 同一台上从 http 换到 https、去掉默认的端口：以后就去那边
      if (to && to.origin !== this.origin && to.hostname === new URL(this.origin).hostname && to.protocol === "https:") this.origin = to.origin;
      if (to?.origin !== this.origin) {
        reply.resume();
        const where = this.say("已跳转到其他网站，未打开", "Redirected to another site, not opened");
        return this.page(res, 200, where, to?.href ?? headers.location);
      }
      headers.location = up(path) + to.href.slice(this.origin.length + 1);
    }

    const type = (headers["content-type"] ?? "").toLowerCase();
    const kind = /\bhtml\b/.test(type) ? "html" : /^text\/css\b/.test(type) ? "css" : /\b(java|ecma)script\b/.test(type) ? "js" : "";
    const packed = headers["content-encoding"];
    const empty = reply.statusCode === 204 || reply.statusCode === 304 || res.req.method === "HEAD";
    const fits = !(Number(headers["content-length"]) > BIG) && (!packed || UNPACK[packed]) && reply.statusCode !== 206;
    if (!kind || empty || !fits) {
      res.writeHead(reply.statusCode, headers);
      return reply.pipe(res);
    }

    const chunks = [];
    const source = packed ? reply.pipe(UNPACK[packed]()) : reply;
    const broken = () => res.destroy();
    reply.on("error", broken);
    source.on("error", broken);
    source.on("data", (chunk) => chunks.push(chunk));
    source.on("end", () => {
      // 只动 ASCII 的地方，别的字节原样：不用管它是什么编码
      const text = Buffer.concat(chunks).toString("latin1");
      const cookies = () => this.cookies.for(plain, { script: true }).map(({ name, value }) => [name, value]);
      const root = up(path);
      const done = kind === "html" ? html(text, plain, this.origin, cookies()) : kind === "css" ? css(text, root, this.origin) : js(text, root);
      const body = Buffer.from(done, "latin1");
      for (const name of ["content-encoding", "content-length", "content-md5", "digest", "accept-ranges"]) delete headers[name];
      res.writeHead(reply.statusCode, { ...headers, "content-length": body.length });
      res.end(body);
    });
  }

  /** 网页开的 WebSocket。 */
  socket(req, socket, head) {
    if (!req.url.startsWith(`${ROOT}/`)) return socket.destroy();
    const out = this.ask(req, req.url.slice(ROOT.length), { connection: "Upgrade", upgrade: "websocket" });
    let far = null;
    const over = () => {
      socket.destroy();
      out.destroy();
      // 换了以后那一头的连接不再归 out 管
      far?.destroy();
    };
    socket.on("error", over).on("close", over);
    out.on("error", over);
    // 上游不肯换：照它说的回
    out.on("response", (reply) => {
      socket.end(`HTTP/1.1 ${reply.statusCode} ${reply.statusMessage}\r\nConnection: close\r\n\r\n`);
      reply.destroy();
    });
    out.on("upgrade", (reply, other, first) => {
      far = other;
      const lines = Object.entries(reply.headers).filter(([name]) => name.startsWith("sec-websocket-"));
      const said = lines.map(([name, value]) => `${name}: ${value}\r\n`).join("");
      socket.write(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n${said}\r\n`);
      far.on("error", over).on("close", over);
      if (first.length) socket.write(first);
      if (head.length) far.write(head);
      far.pipe(socket).pipe(far);
    });
    out.end();
  }
}

module.exports = { Proxy };
