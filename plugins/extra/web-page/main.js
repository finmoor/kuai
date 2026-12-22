// 把设置里填的网页放进标题栏。网页经这台主机打开：看的人不用能直接连上它。
"use strict";

const { fail, keep, log, pages, serve, settings, webPage } = require("./kuai.js");
const { Cookies } = require("./cookies.js");
const { Proxy } = require("./proxy.js");
const { parse } = require("./rewrite.js");

/** 登录过的 Cookie 放在密钥库里，和网址存在一起：换了网址就不带过去 */
const SAVED = "cookies";
let cookies;

async function remembered(origin) {
  if (cookies) return cookies;
  let saved = {};
  try {
    saved = JSON.parse((await keep.get(SAVED)) ?? "{}");
  } catch (err) {
    log("读不出保存的 Cookie", err.message);
  }
  cookies ??= new Cookies(saved.origin === origin ? saved.all : []);
  return cookies;
}

let saving = null;
/** 变了，过一秒存一次。 */
function changed(origin) {
  saving ??= setTimeout(() => {
    saving = null;
    keep.set(SAVED, JSON.stringify({ origin, all: cookies.all })).catch((err) => log("未能保存 Cookie", err.message));
  }, 1000);
}

/** 填的网址；没写 `http://` 的补上。 */
function address() {
  const text = String(settings.url ?? "").trim();
  if (!text) return null;
  const url = parse(/^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : `http://${text}`);
  if (!url || !["http:", "https:"].includes(url.protocol)) throw fail(`网址无效：${text}`, { en: `Invalid address: ${text}` });
  return url;
}

async function show({ by }) {
  const en = by?.lang === "en";
  const url = address();
  if (!url) {
    const text = en ? "Set the address in the plugin's settings." : "请在插件的设置中填写网址。";
    return { blocks: [{ kind: "text", text }] };
  }
  const proxy = new Proxy({
    address: url,
    // 网址里写了账号的：用它
    authorization: settings.authorization || (url.username ? `Basic ${btoa(`${decodeURIComponent(url.username)}:${decodeURIComponent(url.password)}`)}` : ""),
    insecure: settings.insecure === true,
    cookies: await remembered(url.origin),
    changed: () => changed(url.origin),
    say: (zh, other) => (en ? other : zh),
  });
  return webPage((req, res) => proxy.serve(req, res), { socket: (...args) => proxy.socket(...args) });
}

const board = pages({ page: { show } });
serve(board.methods, { on: board.on });
