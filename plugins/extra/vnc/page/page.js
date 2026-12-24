// 远程桌面的画面：noVNC 画，这里管登录、断开重连、剪贴板。
import RFB from "./novnc/core/rfb.js";

const WORDS = {
  "zh-CN": {
    connecting: "正在连接 {name}…",
    signIn: "登录 {name}",
    user: "用户名",
    password: "密码",
    connect: "连接",
    wrong: "用户名或密码不正确",
    refused: "登录失败：{reason}",
    verify: "首次连接 {name}",
    verifyText: "请核对服务器的密钥指纹：\n{key}",
    changed: "服务器密钥已更改",
    changedText: "和上次连接时不同，可能有人在冒充此服务器。\n新的指纹：{key}",
    trust: "信任并连接",
    lost: "连接已断开",
    failed: "无法连接 {name}",
    soon: "{n} 秒后重新连接",
    retry: "重新连接",
    clipboard: "剪贴板",
    clipboardHint: "远程桌面的剪贴板",
    send: "发送到远程桌面",
    scale: "缩放至窗口大小",
    actual: "原始大小",
    tools: "工具栏",
  },
  en: {
    connecting: "Connecting to {name}…",
    signIn: "Sign in to {name}",
    user: "Username",
    password: "Password",
    connect: "Connect",
    wrong: "Incorrect username or password",
    refused: "Sign-in failed: {reason}",
    verify: "First connection to {name}",
    verifyText: "Check the fingerprint of the server key:\n{key}",
    changed: "The server key has changed",
    changedText: "It differs from the last connection. Someone may be impersonating this server.\nNew fingerprint: {key}",
    trust: "Trust and Connect",
    lost: "Disconnected",
    failed: "Could not connect to {name}",
    soon: "Reconnecting in {n} s",
    retry: "Reconnect",
    clipboard: "Clipboard",
    clipboardHint: "Clipboard of the remote desktop",
    send: "Send to Remote Desktop",
    scale: "Scale to Fit",
    actual: "Actual Size",
    tools: "Toolbar",
  },
};
/** 断了以后各等几秒再连，后面的都照最后一个 */
const WAITS = [1, 2, 5, 10];
const XK = { control: 0xffe3, insert: 0xff63 };

const $ = (id) => document.getElementById(id);
const setup = JSON.parse($("setup").textContent);
const words = WORDS[setup.lang] ?? WORDS.en;
const say = (key, fill = {}) => words[key].replace(/\{(\w+)\}/g, (_, name) => fill[name] ?? "");
const name = setup.name;

let rfb = null;
/** 用户在这里填的；没填过用存着的 */
let login = setup.login;
let size = setup.size;
/** 连上过：断了自己重连。没连上过的等用户点 */
let been = false;
let tries = 0;
let timer = 0;
/** 正等用户登录、核对指纹：这时断开不算连接断了 */
let asking = false;

for (const one of document.querySelectorAll("[data-text]")) one.textContent = say(one.dataset.text);
$("handle").title = say("tools");
document.title = name;

/** 中间那块：标题、说明、要用户做什么。什么都不给是收起来。 */
function card({ title, text = "", busy = false, form, act } = {}) {
  $("card").hidden = !title;
  $("card").classList.toggle("busy", busy);
  $("title").textContent = title ?? "";
  $("text").textContent = text;
  $("text").hidden = !text;
  $("login").hidden = !form;
  $("acts").hidden = !act;
  if (act) {
    $("act").textContent = act.text;
    $("act").onclick = act.run;
    $("act").focus();
  }
}

function connect() {
  clearTimeout(timer);
  asking = false;
  drop();
  card({ title: say("connecting", { name }), busy: true });
  const url = new URL("ws", location.href.replace(/^http/, "ws"));
  const now = new RFB($("screen"), url.href, { credentials: { ...login }, shared: true });
  rfb = now;
  now.background = "transparent";
  now.viewOnly = setup.watch;
  sized();
  // 已经换了新的，旧的说什么都不听
  const on = (what, run) => now.addEventListener(what, (event) => rfb === now && run(event.detail));
  on("connect", () => {
    [been, tries] = [true, 0];
    card();
    $("bar").hidden = false;
    now.focus();
  });
  on("credentialsrequired", ({ types }) => ask(types));
  on("securityfailure", ({ reason }) => ask(null, reason ? say("refused", { reason }) : say("wrong")));
  on("serververification", ({ publickey }) => verify(now, publickey));
  on("desktopname", ({ name }) => (document.title = name || setup.name));
  on("clipboard", ({ text }) => copied(text));
  on("disconnect", () => {
    rfb = null;
    if (!asking) lost();
  });
}

function drop() {
  const old = rfb;
  rfb = null;
  old?.disconnect();
}

/** 断了、没连上。 */
async function lost() {
  $("bar").hidden = $("board").hidden = true;
  const reason = await fetch("reason").then((got) => got.text(), () => "");
  // 问的时候又连上了
  if (rfb || asking) return;
  const title = say(been ? "lost" : "failed", { name });
  const act = { text: say("retry"), run: connect };
  if (!been) return card({ title, text: reason, act });
  let left = WAITS[Math.min(tries, WAITS.length - 1)];
  tries += 1;
  const tick = () => {
    if (left === 0) return connect();
    card({ title, text: [reason, say("soon", { n: left })].filter(Boolean).join("\n"), act });
    left -= 1;
    timer = setTimeout(tick, 1000);
  };
  tick();
}

/** 登录方式要哪几样；`wrong` 是刚才那次为什么不行。 */
let types = ["password"];
function ask(needs, wrong) {
  types = needs ?? types;
  asking = true;
  card({ title: say("signIn", { name }), form: true });
  $("userRow").hidden = !types.includes("username");
  $("passwordRow").hidden = !types.includes("password");
  $("user").value = login.username ?? "";
  $("password").value = "";
  $("wrong").hidden = !wrong;
  $("wrong").textContent = wrong ?? "";
  $(types.includes("username") && !login.username ? "user" : "password").focus();
}
$("login").addEventListener("submit", (event) => {
  event.preventDefault();
  login = { username: $("user").value, password: $("password").value };
  // 服务器还等着就接着答，等不及断了的重新连
  if (rfb && $("wrong").hidden) {
    asking = false;
    card({ title: say("connecting", { name }), busy: true });
    rfb.sendCredentials(login);
  } else connect();
});

/** 服务器给了公钥的（RealVNC 这些）：没信任过、和上次不一样的让用户核对。 */
async function verify(now, key) {
  asking = true;
  const body = new Uint8Array(key);
  const got = await fetch("key", { method: "POST", body });
  const said = got.ok ? await got.json() : await got.text();
  if (rfb !== now) return;
  // 记着的公钥读不了：说清楚，不当成头一次连
  if (!got.ok) {
    drop();
    return card({ title: say("failed", { name }), text: said, act: { text: say("retry"), run: connect } });
  }
  const { fingerprint, known, changed } = said;
  const accept = () => {
    asking = false;
    card({ title: say("connecting", { name }), busy: true });
    now.approveServer();
  };
  if (known) return accept();
  const run = async () => {
    await fetch("trust", { method: "POST", body });
    if (rfb === now) accept();
    else connect();
  };
  card({
    title: say(changed ? "changed" : "verify", { name }),
    text: say(changed ? "changedText" : "verifyText", { key: fingerprint }),
    act: { text: say("trust"), run },
  });
}

// ---------- 大小 ----------

function sized() {
  if (rfb) {
    rfb.scaleViewport = size !== "actual";
    rfb.resizeSession = size === "resize" && !setup.watch;
  }
  $("size").textContent = say(size === "actual" ? "scale" : "actual");
}
$("size").addEventListener("click", () => {
  size = size === "actual" ? (setup.size === "actual" ? "scale" : setup.size) : "actual";
  sized();
  rfb?.focus();
});

// ---------- 剪贴板 ----------

/** 远程复制了：能直接放进本机剪贴板就放，不让的留在剪贴板那块里，按钮上点一个点。 */
async function copied(text) {
  $("copied").value = text;
  const done = navigator.clipboard?.writeText(text).then(() => true, () => false);
  $("clip").classList.toggle("fresh", !(await done) && $("board").hidden);
}

/** 按着的 Ctrl、Shift 远程已经知道，补上没让 noVNC 看见的那个键。 */
function press({ code, key }) {
  rfb?.sendKey(code === "Insert" ? XK.insert : key.charCodeAt(0), code);
}

// 粘贴：不让 noVNC 拦下这个键，浏览器才会给剪贴板里的字；先把字送过去，再按键
let pasting = null;
addEventListener("keydown", (event) => {
  const paste =
    !event.altKey && !event.metaKey &&
    (event.ctrlKey ? event.code === "KeyV" && event.key.length === 1 : event.shiftKey && event.code === "Insert");
  if (!paste || !rfb || setup.watch || !$("screen").contains(event.target)) return;
  event.stopImmediatePropagation();
  clearTimeout(pasting?.late);
  const { code, key } = event;
  // 剪贴板里不是字、浏览器不给：只按键
  pasting = { code, key, late: setTimeout(() => settle(""), 80) };
}, true);
addEventListener("paste", (event) => {
  if (!pasting) return;
  event.preventDefault();
  settle(event.clipboardData.getData("text/plain"));
});
function settle(text) {
  const { code, key, late } = pasting;
  clearTimeout(late);
  pasting = null;
  if (text) rfb?.clipboardPasteFrom(text);
  press({ code, key });
}

function board(open) {
  $("board").hidden = !open;
  $("clip").setAttribute("aria-pressed", open);
  if (open) {
    $("clip").classList.remove("fresh");
    $("copied").focus();
    $("copied").select();
  } else rfb?.focus();
}
$("clip").addEventListener("click", () => board($("board").hidden));
$("send").addEventListener("click", () => {
  rfb?.clipboardPasteFrom($("copied").value);
  board(false);
});

// ---------- 工具栏 ----------

function bar(open) {
  $("bar").classList.toggle("open", open);
  $("handle").setAttribute("aria-expanded", open);
  if (!open) board(false);
}
$("handle").addEventListener("click", () => bar(!$("bar").classList.contains("open")));
$("cad").addEventListener("click", () => {
  rfb?.sendCtrlAltDel();
  rfb?.focus();
});
$("cad").hidden = $("send").hidden = setup.watch;
$("screen").addEventListener("pointerdown", () => bar(false));

connect();
