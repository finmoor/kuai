// 额度：OpenCode 本月花了多少，占每月预算的百分之几。花费是 OpenCode 自己记的（和 `opencode stats` 是同一份），
// 向它在本机的后台服务要，不联网、不碰登录。
"use strict";

const fs = require("node:fs/promises");
const path = require("node:path");

const { codes, fail, load, save, serve, settings } = require("./kuai.js");

const DAY = 24 * 60 * 60 * 1000;
const LOCAL = ["127.0.0.1", "localhost", "[::1]"];

/** OpenCode 的后台服务：它把地址和密码写在状态目录里。没起过、地址不是本机的回 null。 */
async function service(home) {
  const state = process.env.XDG_STATE_HOME || path.join(home, ".local", "state");
  try {
    const { url, password } = JSON.parse(await fs.readFile(path.join(state, "opencode", "service.json"), "utf8"));
    return LOCAL.includes(new URL(url).hostname) ? { url, password } : null;
  } catch {
    return null;
  }
}

/** 从 `from` 到现在花了多少美元；服务没在运行回 null。 */
async function spent(home, from, signal) {
  const found = await service(home);
  if (!found) return null;
  const url = new URL("/api/experimental/session/stats", found.url);
  url.search = new URLSearchParams({ from, tools: "none" });
  let reply;
  let text;
  try {
    const authorization = `Basic ${Buffer.from(`opencode:${found.password}`).toString("base64")}`;
    reply = await fetch(url, { headers: { authorization }, signal });
    text = await reply.text();
  } catch (err) {
    if (signal.aborted) throw err;
    return null;
  }
  const old = () => fail("此版本的 OpenCode 不提供花费统计，请更新", { code: codes.UNSUPPORTED, en: "This version of OpenCode does not report its spending. Update it" });
  if (reply.status === 404) throw old();
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    // 旧版对不认得的路径回一个网页
    if (reply.ok) throw old();
  }
  const cost = reply.ok ? body?.data?.cost : undefined;
  if (typeof cost !== "number") throw fail(`OpenCode 未返回花费（HTTP ${reply.status}）`, { code: codes.UNEXPECTED, en: `OpenCode did not report its spending (HTTP ${reply.status})` });
  return cost;
}

/** 什么时候的数：`14:03`，不是今天的带日期 `12-21 14:03`。 */
function stamp(at, now) {
  const two = (number) => String(number).padStart(2, "0");
  const then = new Date(at);
  const time = `${two(then.getHours())}:${two(then.getMinutes())}`;
  return then.toDateString() === now.toDateString() ? time : `${two(then.getMonth() + 1)}-${two(then.getDate())} ${time}`;
}

async function quota({ ctx }, { signal }) {
  const { budget } = settings;
  if (!(budget > 0)) throw fail("请在插件的设置中填写每月预算", { code: codes.BAD_PARAMS, en: "Set the monthly budget in the plugin settings" });

  // 从本月 1 号零点到下月 1 号零点，照这台主机的时区
  const now = new Date();
  const from = new Date(now.getFullYear(), now.getMonth(), 1).getTime();
  const to = new Date(now.getFullYear(), now.getMonth() + 1, 1).getTime();
  let cost = await spent(ctx.home, from, signal);
  let since = "";
  if (cost === null) {
    // 服务没在运行：给上次的，写明是什么时候的。`opencode --standalone` 不经服务，这一阵花的不在里面
    const kept = load("spent.json", {});
    if (kept.from !== from) throw fail("OpenCode 的后台服务未在运行", { en: "The OpenCode service is not running" });
    cost = kept.cost;
    since = ` · ${stamp(kept.at, now)}`;
  } else {
    save("spent.json", { from, cost, at: now.getTime() });
  }
  return {
    plan: `$${cost.toFixed(2)} / $${budget}${since}`,
    windows: [{ span: "30d", used: Math.min(100, Math.ceil((cost / budget) * 100)), resets: to / 1000, minutes: Math.round((to - from) / DAY) * 1440 }],
  };
}

module.exports = { stamp };

if (require.main === module) serve({ quota });
