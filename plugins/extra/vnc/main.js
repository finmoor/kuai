// VNC 远程桌面：网页里的 noVNC 说 RFB，这里把它的 WebSocket 接到服务器的端口上。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const path = require("node:path");

const { codes, fail, load, log, notify, save, serve, webPage, webSocket } = require("./kuai.js");
const { dial, test, why } = require("./vnc.js");

const PAGE = path.join(__dirname, "page");
const TYPES = { ".css": "text/css", ".html": "text/html", ".js": "text/javascript" };
/** 打开时连上的那条，网页多久不来接就放掉 */
const KEEP = 20_000;

/** 开着的，按 key */
const open = new Map();

/** `address` 是说给人看的、记服务器公钥用的：经跳板机时 `values` 里的是本机的。 */
function target(values, address) {
  const host = values.host.trim().replace(/^\[|\]$/g, "");
  const { port } = values;
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw fail("端口须为 1～65535 的整数", { code: codes.BAD_PARAMS, en: "The port must be a whole number from 1 to 65535" });
  }
  const name = address || `${net.isIPv6(host) ? `[${host}]` : host}:${port}`;
  return { ...values, host, port, name, user: (values.user ?? "").trim() };
}

/** 连不上的写成给人看的。 */
async function plain(to, signal, work) {
  try {
    return await work();
  } catch (err) {
    if (signal.aborted || typeof err.code === "number") throw err;
    if (err.needs) throw fail("服务器要求密码", { code: codes.LOGIN, en: "The server requires a password" });
    if (err.login) throw fail("密码不正确", { code: codes.LOGIN, en: "Incorrect password" });
    const [zh, en] = why(err);
    throw fail(`无法连接 ${to.name}：${zh}`, { en: `Could not connect to ${to.name}: ${en}` });
  }
}

/** 一条连接的网页。`line` 是已经连上的那条，头一个来的 WebSocket 接着用。 */
async function show(key, to, lang, line) {
  const zh = lang !== "en";
  let reason = "";
  const drop = () => {
    line?.socket.destroy();
    line = undefined;
  };
  const late = setTimeout(drop, KEEP);
  line?.socket.on("error", drop).on("close", () => (line = undefined));

  /** 网页的 `ws`：一条到服务器的连接，两头来回转。 */
  async function relay(req, socket, head) {
    const web = webSocket(req, socket, head);
    if (!web) return;
    let gone = false;
    web.on("close", () => (gone = true)).on("error", () => {});
    const state = (state, text = "") => open.get(key) === page && notify("connect.state", { key, state, text });
    let now = line;
    line = undefined;
    try {
      now ??= await dial(to);
    } catch (err) {
      reason = why(err)[zh ? 0 : 1];
      state("down", reason);
      return web.destroy();
    }
    const { socket: vnc, head: first } = now;
    if (gone) return vnc.destroy();
    vnc.removeAllListeners();
    reason = "";
    state("up");
    const end = (err) => {
      if (vnc.ended) return;
      vnc.ended = true;
      // 网页自己关的不算断
      if (!gone) {
        reason = err ? why(err)[zh ? 0 : 1] : "";
        state("down", reason);
      }
      web.end();
      vnc.destroy();
    };
    vnc.on("error", end).on("close", () => end());
    // 网页走了：数据堵着时 `web` 的 close 要等读完才来
    socket.on("close", () => {
      gone = true;
      end();
    });
    web.write(first);
    vnc.pipe(web, { end: false });
    web.pipe(vnc, { end: false });
  }

  /** 服务器的公钥：`{fingerprint, known, changed}`。 */
  function judge(bytes, trust) {
    const fingerprint = crypto.createHash("sha256").update(bytes).digest("hex").toUpperCase().match(/../g).join(":");
    const known = load("servers.json", {});
    const was = known[to.name];
    if (trust) save("servers.json", { ...known, [to.name]: fingerprint });
    return { fingerprint, known: was === fingerprint, changed: Boolean(was) && was !== fingerprint };
  }

  function answer(req, res) {
    const where = decodeURIComponent(new URL(req.url, "http://x").pathname).slice(1) || "index.html";
    if (req.method === "POST" && (where === "key" || where === "trust")) {
      const parts = [];
      let size = 0;
      req.on("data", (part) => ((size += part.length) > 65536 ? req.destroy() : parts.push(part)));
      return req.on("end", () => {
        try {
          const answer = JSON.stringify(judge(Buffer.concat(parts), where === "trust"));
          res.setHeader("Content-Type", "application/json").end(answer);
        } catch (err) {
          // 记着的公钥读不了：不当成头一次连，也不为这个退出
          log(err.message);
          res.writeHead(500, { "Content-Type": "text/plain; charset=utf-8" }).end(zh ? err.message : (err.en ?? err.message));
        }
      });
    }
    res.setHeader("Cache-Control", "no-store");
    if (where === "reason") return res.setHeader("Content-Type", "text/plain; charset=utf-8").end(reason);
    const file = path.join(PAGE, where);
    const type = TYPES[path.extname(file)];
    if (!type || !file.startsWith(PAGE + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.setHeader("Content-Type", `${type}; charset=utf-8`);
    if (where !== "index.html") return fs.createReadStream(file).pipe(res);
    const { name, size, watch } = to;
    const login = { ...(to.user && { username: to.user }), ...(to.password && { password: to.password }) };
    const setup = JSON.stringify({ lang: zh ? "zh-CN" : "en", name, size, watch: Boolean(watch), login });
    const fill = { lang: zh ? "zh-CN" : "en", setup: setup.replaceAll("<", "\\u003c") };
    res.end(fs.readFileSync(file, "utf8").replace(/\{(lang|setup)\}/g, (_, one) => fill[one]));
  }

  const { web, close } = await webPage(answer, { socket: relay });
  const page = {
    web,
    close() {
      clearTimeout(late);
      drop();
      close();
    },
  };
  return page;
}

serve(
  {
    async "connect.test"({ values, address, by }, { signal }) {
      const to = target(values, address);
      const { version, name, checked } = await plain(to, signal, () => test(to, signal));
      const unsure = !checked && (by.lang === "en" ? "sign-in not verified" : "未验证登录");
      return { message: [name, `RFB ${version}`, unsure].filter(Boolean).join(" · ") };
    },
    async "connect.open"({ key, values, address, again, by }, { signal }) {
      const to = target(values, address);
      // 插件重起过的不先试：连不连得上网页自己会说、会重连
      const line = again ? undefined : await plain(to, signal, () => dial(to, signal));
      const page = await show(key, to, by.lang, line);
      open.get(key)?.close();
      open.set(key, page);
      return { web: page.web };
    },
  },
  {
    on: {
      "connect.close": ({ key }) => {
        open.get(key)?.close();
        open.delete(key);
      },
    },
  },
);
