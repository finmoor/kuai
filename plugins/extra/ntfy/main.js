// 通知渠道：发到 ntfy。用它的 JSON 写法（https://docs.ntfy.sh/publish/#publish-as-json）。
"use strict";

const { codes, fail, serve } = require("./kuai.js");

/** 要人处理的响得重一些：5 是最高，3 是平常 */
const PRIORITY = { ask: 4, task_failed: 4 };

/** 对方回的里面写了什么错。 */
async function reason(reply) {
  const text = await reply.text().catch(() => "");
  try {
    return JSON.parse(text).error ?? "";
  } catch {
    return "";
  }
}

serve({
  async "notify.send"({ values, notice }) {
    let url;
    try {
      // 照 JSON 发的一律发到根路径，主题写在内容里
      url = new URL("/", values.server);
    } catch {
      throw fail(`服务器地址无效：${values.server}`, { code: codes.BAD_PARAMS, en: `Invalid server address: ${values.server}` });
    }
    let reply;
    try {
      reply = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...(values.token ? { Authorization: `Bearer ${values.token}` } : {}) },
        body: JSON.stringify({
          topic: values.topic,
          title: notice.host ? `[${notice.host}] ${notice.title}` : notice.title,
          message: notice.text || notice.title,
          priority: PRIORITY[notice.kind] ?? 3,
        }),
        signal: AbortSignal.timeout(20000),
      });
    } catch (err) {
      const why = err.cause?.code ?? err.cause?.message ?? err.message;
      throw fail(`无法连接 ${url.host}（${why}）`, { en: `Cannot reach ${url.host} (${why})` });
    }
    if (!reply.ok) {
      const why = [`HTTP ${reply.status}`, await reason(reply)].filter(Boolean).join(" ");
      throw fail(`${url.host} 拒收：${why}`, { en: `${url.host} refused it: ${why}` });
    }
  },
});
