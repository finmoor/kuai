// 提交说明、标题怎么写，git 的输出里挑哪一行说。
"use strict";

/** 回复取头几行、几个字：提交说明里放不下全文 */
const LINES = 10;
const CHARS = 1000;

/** 回复的头几行：空行不算在内，但照样留着段落。 */
function head(reply) {
  const kept = [];
  let count = 0;
  for (const line of reply.replace(/\r/g, "").trim().split("\n")) {
    if (line.trim()) count += 1;
    if (count > LINES) break;
    kept.push(line.trimEnd());
  }
  const text = kept.join("\n").trimEnd();
  const cut = [...text].slice(0, CHARS).join("");
  return cut.length < text.length || text.length < reply.trim().length ? `${cut}…` : cut;
}

/** 本地的日期，`2026-12-23`。 */
function today(now = new Date()) {
  const two = (n) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

/** 照模板写提交说明。空的（模板只有 `{reply}`、没有回复）用任务名称。 */
function fill(template, { task, reply = "" }, now) {
  const words = { task, reply: head(reply), date: today(now) };
  const text = template.replace(/\\n/g, "\n").replace(/\{(task|reply|date)\}/g, (_, name) => words[name]);
  return `${text.replace(/\n{3,}/g, "\n\n").trim() || task || today(now)}\n`;
}

/** 合并请求的标题。 */
const titled = (title, task, now) => title?.trim() || `${task} · ${today(now)}`;

/** 出错时说哪一行：git 说了 `fatal:`、`error:`、`! [rejected]` 的，不然最后一行。 */
function last(text) {
  const lines = text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const said = lines.find((line) => /^(remote: )?(fatal|error|ERROR):|^! \[/.test(line)) ?? lines.at(-1) ?? "";
  return said.replace(/^(remote: )?(fatal|error|ERROR): /, "");
}

module.exports = { fill, head, last, titled, today };
