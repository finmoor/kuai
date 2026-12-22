// 访问环境变量 HTTP_CHECK 里写的网址，照要求核对。对的退出码 0，不对的 1；最后一行是结果。
"use strict";

/** 最多读这么多 */
const MOST = 10 << 20;

/** 去掉控制字符：响应里的转义序列不能动到终端。 */
const plain = (text) => text.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "");

/** 连不上是为什么：`fetch` 只说 fetch failed，真的原因在 `cause` 里。 */
function why(err) {
  const cause = err.cause ?? err;
  return cause.code ?? cause.errors?.[0]?.code ?? cause.message ?? String(err);
}

/** 读响应，最多 `MOST` 字节。 */
async function read(response) {
  const parts = [];
  let size = 0;
  for await (const part of response.body ?? []) {
    parts.push(part);
    size += part.length;
    if (size >= MOST) break;
  }
  return { text: Buffer.concat(parts).toString("utf8"), size };
}

/** 核对一次，回 `{ok, lines}`：要显示的各行，最后一行是结果。 */
async function check({ url, status = 200, limit = 10, has = "", lang = "zh-CN" }) {
  const say = (zh, en) => (lang === "en" ? en : zh);
  const lines = [`GET ${url}`];
  const started = performance.now();
  try {
    const redirect = status >= 300 && status < 400 ? "manual" : "follow";
    const response = await fetch(url, { redirect, signal: AbortSignal.timeout(limit * 1000), headers: { "user-agent": "kuai-http-check" } });
    const { text, size } = await read(response);
    const took = Math.round(performance.now() - started);
    const got = `${response.status} · ${say(`${took} 毫秒`, `${took} ms`)} · ${say(`${size} 字节`, `${size} bytes`)}`;
    lines.push(got);
    const wrong = response.status !== status ? say(`状态码为 ${response.status}，应为 ${status}`, `Status code is ${response.status}, expected ${status}`) : has && !text.includes(has) ? say(`响应中没有「${has}」`, `The response does not contain "${has}"`) : "";
    if (!wrong) return { ok: true, lines };
    // 看得出是哪里不对：开头的一段
    lines.push(...plain(text).split("\n").slice(0, 20).map((line) => line.slice(0, 300)), wrong);
  } catch (err) {
    const late = err.name === "TimeoutError" || err.cause?.name === "TimeoutError";
    lines.push(late ? say(`${limit} 秒内未响应`, `No response within ${limit} seconds`) : say(`无法访问：${why(err)}`, `Cannot reach it: ${why(err)}`));
  }
  return { ok: false, lines };
}

module.exports = { check };

if (require.main === module) {
  check(JSON.parse(process.env.HTTP_CHECK)).then(({ ok, lines }) => {
    console.log(plain(lines.join("\n")));
    process.exitCode = ok ? 0 : 1;
  });
}
