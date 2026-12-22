// 通知渠道：发到 ntfy。用它的 JSON 写法（https://docs.ntfy.sh/publish/#publish-as-json）。
"use strict";

const { codes, fail, serve } = require("./kuai.js");

/** 要人处理的响得重一些：5 是最高，3 是平常 */
const PRIORITY = { ask: 4, task_failed: 4 };
/** 等服务器回答多久，毫秒。 */
const WAIT = 20_000;

const wrong = (message, en) => fail(message, { code: codes.BAD_PARAMS, en });

/** 填的服务器 → 发到哪。照 JSON 发的一律发到根路径，主题写在内容里。 */
function endpoint(server) {
  let url = null;
  try {
    url = new URL("/", server.trim());
  } catch {}
  if (!url || !/^https?:$/.test(url.protocol)) {
    throw wrong("服务器地址无效，应以 https:// 或 http:// 开头", "Invalid server address. It should start with https:// or http://");
  }
  if (url.username || url.password) {
    throw wrong("服务器地址中不能带账号和密码，请改填访问令牌", "The server address cannot contain a user name and password. Use an access token instead");
  }
  return url;
}

/** 复制来的令牌前后常带空白；里面有别的字符就不是令牌，放进请求头会报出一整串来。 */
function authorization(token = "") {
  const text = token.trim();
  if (/[^\x21-\x7e]/.test(text)) {
    throw wrong("访问令牌无效，只能包含英文字母、数字和符号", "Invalid access token. It can only contain ASCII letters, digits and symbols");
  }
  return text ? { Authorization: `Bearer ${text}` } : {};
}

/** 回的是 JSON 就是它，不是的回 {}。 */
function parsed(text) {
  try {
    return JSON.parse(text) ?? {};
  } catch {
    return {};
  }
}

async function send({ values, notice }, { signal, wait = WAIT }) {
  const url = endpoint(values.server);
  const headers = { "Content-Type": "application/json", ...authorization(values.token) };
  const timeout = AbortSignal.timeout(wait);
  let reply;
  let answer;
  try {
    reply = await fetch(url, {
      method: "POST",
      headers,
      body: JSON.stringify({
        topic: values.topic.trim(),
        title: notice.host ? `[${notice.host}] ${notice.title}` : notice.title,
        message: notice.text || notice.title,
        priority: PRIORITY[notice.kind] ?? 3,
      }),
      // 跟着跳转的话 POST 会变成 GET：对方回了 200，通知却没发出去
      redirect: "manual",
      signal: AbortSignal.any([signal, timeout]),
    });
    answer = parsed(await reply.text());
  } catch (err) {
    if (timeout.aborted) throw fail(`${url.host} 没有响应`, { code: codes.TIMEOUT, en: `No response from ${url.host}` });
    const why = err.cause?.code ?? err.cause?.message ?? err.message;
    throw fail(`无法连接 ${url.host}（${why}）`, { en: `Cannot reach ${url.host} (${why})` });
  }
  const to = reply.status >= 300 && reply.status < 400 && reply.headers.get("location");
  if (to) {
    const { origin } = new URL(to, url);
    if (origin !== url.origin) throw fail(`服务器跳转到 ${origin}，请填写 ntfy 的实际地址`, { en: `The server redirects to ${origin}. Enter the actual address of ntfy` });
  }
  if (reply.ok && answer.event === "message") return;
  if (reply.ok || to) throw fail(`${url.host} 不是 ntfy 服务器`, { en: `${url.host} is not an ntfy server` });
  const why = [`HTTP ${reply.status}`, answer.error].filter(Boolean).join(" ");
  throw fail(`${url.host} 拒收：${why}`, { en: `${url.host} refused it: ${why}` });
}

module.exports = { send };

if (require.main === module) serve({ "notify.send": send });
