// 和托管平台的接口说话，回答一律是 JSON。github、gitlab 两个插件里各一份，一模一样。
"use strict";

const { codes, fail } = require("./kuai.js");

/** 等对方回答多久，毫秒。 */
const WAIT = 25_000;
/** 说限流了，又没说多久：等一分钟，毫秒。 */
const REST = 60_000;
/** 最多跟几次跳转：仓库改过名的会跳到新名字的接口 */
const HOPS = 3;

const wrong = (message, en) => fail(message, { code: codes.BAD_PARAMS, en });

/** 填的接口地址 → 末尾没有 `/` 的。 */
function address(text) {
  let url = null;
  try {
    url = new URL(text.trim());
  } catch {}
  if (!url || !/^https?:$/.test(url.protocol)) {
    throw wrong("接口地址无效，应以 https:// 或 http:// 开头", "Invalid API address. It should start with https:// or http://");
  }
  if (url.username || url.password) {
    throw wrong("接口地址中不能带账号和密码", "The API address cannot contain a user name and password");
  }
  return `${url.origin}${url.pathname.replace(/\/+$/, "")}`;
}

/** 复制来的令牌前后常带空白；里面有别的字符就不是令牌，放进请求头会报出一整串来。 */
function authorization(token = "") {
  const text = token.trim();
  if (/[^\x21-\x7e]/.test(text)) {
    throw wrong("令牌无效，只能包含英文字母、数字和符号", "Invalid token. It can only contain ASCII letters, digits and symbols");
  }
  return text ? { Authorization: `Bearer ${text}` } : {};
}

/** 请求头里写着要等多少毫秒，没写是 undefined。GitHub、GitLab 的只差开头的 `x-`。 */
function told(headers, now) {
  const read = (name) => {
    const text = headers.get(name) ?? headers.get(`x-${name}`);
    return text === null || !Number.isFinite(Number(text)) ? undefined : Number(text);
  };
  const after = read("retry-after");
  if (after !== undefined) return after * 1000;
  if (read("ratelimit-remaining") !== 0) return undefined;
  const reset = read("ratelimit-reset");
  return reset ? Math.max(reset * 1000 - now, 1000) : REST;
}

/** 限流了是还要等多少毫秒，没限流是 undefined。`said`：内容里写明了限流，GitHub 的 GraphQL 这时回的是 200。 */
function resting(status, headers, { said = false, now = Date.now() } = {}) {
  const wait = told(headers, now);
  if (said || status === 429) return wait ?? REST;
  return status === 403 ? wait : undefined;
}

/** 不用防人偷听的：这台机器自己。 */
const LOCAL = /^(127(\.\d+){3}|localhost|\[::1\])$/;
/** 明文的站点 → 实际问哪个 */
const moved = new Map();

/** 服务器把 http 跳到 https 的，一开始就问 https：带着令牌去问就明文发出去了，先不带令牌问一次。 */
async function secured(url, signal) {
  if (url.protocol !== "http:" || LOCAL.test(url.hostname)) return url;
  if (!moved.has(url.origin)) {
    const reply = await fetch(url, { headers: { "User-Agent": "kuai-plugin" }, redirect: "manual", signal });
    await reply.body?.cancel();
    const to = new URL(reply.headers.get("location") ?? url, url);
    moved.set(url.origin, to.protocol === "https:" && to.hostname === url.hostname ? to.origin : url.origin);
  }
  return new URL(url.pathname + url.search, moved.get(url.origin));
}

const limited = (host, retry) => fail(`${host} 限制了请求频率，请稍后重试`, { code: codes.BUSY, en: `${host} is limiting requests. Try again later`, retry });

/**
 * 问一次，回 `{status, headers, body}`：`body` 是解析好的 JSON，不是 JSON 的是 undefined。连不上、没回答、限流了抛错，
 * 别的状态码自己看。
 */
async function call(url, { method = "GET", headers = {}, body, signal, wait = WAIT } = {}) {
  const timeout = AbortSignal.timeout(wait);
  const ended = signal ? AbortSignal.any([signal, timeout]) : timeout;
  let at = new URL(url);
  let reply;
  let text;
  try {
    if (headers.Authorization) at = await secured(at, ended);
    for (let hop = 0; ; hop += 1) {
      reply = await fetch(at, {
        method,
        headers: { Accept: "application/json", "User-Agent": "kuai-plugin", ...(body ? { "Content-Type": "application/json" } : {}), ...headers },
        body: body && JSON.stringify(body),
        // 自己跟：POST 跟着跳转会变成 GET，令牌也不能带到别的地址去
        redirect: "manual",
        signal: ended,
      });
      const to = reply.status >= 300 && reply.status < 400 && reply.headers.get("location");
      if (!to) break;
      const next = new URL(to, at);
      if (next.origin !== at.origin) {
        throw fail(`${at.host} 跳转到 ${next.origin}，请检查接口地址`, { en: `${at.host} redirects to ${next.origin}. Check the API address` });
      }
      if (hop === HOPS) throw fail(`${at.host} 跳转次数过多`, { en: `Too many redirects from ${at.host}` });
      await reply.body?.cancel();
      at = next;
    }
    text = await reply.text();
  } catch (err) {
    if (err.code < 0) throw err;
    if (timeout.aborted) throw fail(`${at.host} 没有响应`, { code: codes.TIMEOUT, en: `No response from ${at.host}` });
    const why = err.cause?.code ?? err.cause?.message ?? err.message;
    throw fail(`无法连接 ${at.host}（${why}）`, { en: `Cannot reach ${at.host} (${why})` });
  }
  const retry = resting(reply.status, reply.headers);
  if (retry !== undefined) throw limited(at.host, retry);
  let answer;
  try {
    answer = JSON.parse(text);
  } catch {}
  return { status: reply.status, headers: reply.headers, body: answer };
}

module.exports = { address, authorization, call, limited, resting, wrong };
