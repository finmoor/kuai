// 读 pi 存的会话记录（一行一条 JSON），出对话的条目。
//
// 记录的写法（1.2.0 上核对过）：
//
// - 第一行是会话的头；之后每条有 `id`、`parentId`，连成一棵树：在程序里回到前面另起一支（/tree）时，新的
//   一条接在前面那条下面。现在这一支 = 从最后一行往上走到头。
// - `message` 的 `role`：`user`、`assistant`（`content` 里是 `thinking`、`text`、`toolCall`）、`toolResult`
//   （用 `toolCallId` 对上调用）、`system`（不显示）。`assistant` 的 `stopReason` 是 `toolUse` 时这一轮还没完。
// - `model_change`、`thinking_level_change` 是现在的模型、思考深度。
// - 图在 `content` 里：`{"type":"image","data":…,"mimeType":…}`，人附的和 `read` 读出来的都是。
"use strict";

const { entries, peek } = require("./jsonl.js");

const OUTPUT_MAX = 64 * 1024;
/** 人说的话：先照字面挑出来，再解析 */
const FROM_USER = (line) => line.includes('"role":"user"');

function clip(text) {
  return text.length > OUTPUT_MAX ? text.slice(text.length - OUTPUT_MAX) : text;
}

function textOf(content) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .filter((part) => part.type === "text")
    .map((part) => part.text ?? "")
    .join("\n");
}

function pictures(content) {
  return (Array.isArray(content) ? content : []).filter((part) => part.type === "image");
}

/** 内容里的图，编号是 `<这一条的 id>#<第几张>`。只写编号和格式，要看时再取（[image]）。 */
function imagesOf(id, content) {
  const images = pictures(content);
  return images.length > 0 ? { images: images.map((part, index) => ({ id: `${id}#${index}`, mime: part.mimeType ?? "" })) } : {};
}

/** 记录里的一张图；没有是 null。 */
async function image(file, id) {
  const [, wanted, index] = /^(.*)#(\d+)$/.exec(id) ?? [];
  if (!wanted) return null;
  for await (const { id: one, message } of entries(file, (line) => line.includes(wanted))) {
    const part = one === wanted && pictures(message?.content)[index];
    if (part) return { mime: part.mimeType ?? "", data: part.data };
  }
  return null;
}

/** 一次工具调用 → 条目的内容。 */
function toolBody(name, args) {
  const input = JSON.stringify(args ?? {});
  const target = String(args?.path ?? args?.file_path ?? "");
  switch (name) {
    case "bash":
      return { kind: "command", command: String(args?.command ?? ""), output: "" };
    case "read":
      return { kind: "tool", class: "read", name, target, detail: args?.offset ? `${args.offset}+${args.limit ?? ""}` : "", output: "" };
    case "ls":
    case "find":
      return { kind: "tool", class: "list", name, target: String(args?.pattern ?? target), detail: args?.pattern ? target : "", output: "" };
    case "grep":
      return { kind: "tool", class: "search", name, target: String(args?.pattern ?? ""), detail: target, output: "" };
    case "write": {
      const lines = String(args?.content ?? "").split("\n");
      return {
        kind: "edit",
        files: [{ path: target, op: "add", hunks: [{ old_start: 0, new_start: 1, lines: lines.map((line) => `+${line}`) }], added: lines.length, removed: 0 }],
        output: "",
      };
    }
    case "edit": {
      // 一处或几处「把这段换成那段」
      const edits = Array.isArray(args?.edits) ? args.edits : [{ oldText: args?.oldText, newText: args?.newText }];
      const hunks = edits.map((edit) => ({
        old_start: 0,
        new_start: 0,
        lines: [
          ...String(edit.oldText ?? "").split("\n").map((line) => `-${line}`),
          ...String(edit.newText ?? "").split("\n").map((line) => `+${line}`),
        ],
      }));
      const count = (sign) => hunks.reduce((sum, hunk) => sum + hunk.lines.filter((line) => line.startsWith(sign)).length, 0);
      return { kind: "edit", files: [{ path: target, op: "update", hunks, added: count("+"), removed: count("-") }], output: "" };
    }
    default:
      return { kind: "tool", class: name.startsWith("mcp") ? "mcp" : "other", name, target, input, output: "" };
  }
}

/** 从头读一份记录的，见 jsonl.js 的 `Book`。 */
function reader(items) {
  // 调用的编号 → 条目的编号；还没等到结果的几条
  const calls = new Map();
  const waiting = new Set();
  let info = { turn: 0 };
  let last;
  let turn = 0;
  let began = 0;

  const tell = (more) => {
    info = { ...info, ...more };
    items.info = info;
  };
  tell({});

  const close = (at, stop) => {
    items.put({ id: `t${turn}`, turn, at, end: at, status: "done", kind: "turn", ms: Math.max(0, at - began), stop });
    items.open = false;
    // 被打断的：没等到结果的调用
    for (const id of waiting) items.put({ ...items.get(id), status: "stopped" });
    waiting.clear();
  };

  const messages = {
    user({ id, message }, at) {
      // 上一轮没写完就说了下一句（被打断的）
      if (items.open) close(at, "interrupted");
      turn += 1;
      began = at;
      items.open = true;
      items.put({ id, turn, at, status: "done", kind: "user", text: textOf(message.content), ...imagesOf(id, message.content) });
    },

    assistant({ id: entry, message }, at) {
      (message.content ?? []).forEach((part, index) => {
        const id = `${entry}.${index}`;
        if (part.type === "thinking" && part.thinking) items.put({ id, turn, at, status: "done", kind: "reasoning", text: part.thinking });
        else if (part.type === "text" && part.text) items.put({ id, turn, at, status: "done", kind: "assistant", text: part.text });
        else if (part.type === "toolCall") {
          const call = part.id ?? id;
          items.put({ id: call, turn, at, status: "running", ...toolBody(String(part.name ?? ""), part.arguments) });
          calls.set(part.id, call);
          waiting.add(call);
        }
      });
      tell({ turn, ...(message.usage?.totalTokens ? { context: { used: message.usage.totalTokens, max: 0 } } : {}) });
      const end = message.timestamp && message.durationMs ? message.timestamp + message.durationMs : at;
      if (message.stopReason === "toolUse") return;
      if (message.stopReason === "error") items.put({ id: `${entry}.error`, turn, at: end, status: "failed", kind: "error", text: String(message.errorMessage ?? "") });
      close(end, { aborted: "interrupted", error: "error" }[message.stopReason] ?? "done");
    },

    toolResult({ id, message }, at) {
      const call = calls.get(message.toolCallId);
      if (call === undefined) return;
      waiting.delete(call);
      const item = items.get(call);
      items.put({
        ...item,
        output: clip(textOf(message.content)),
        ...(item.kind === "tool" ? imagesOf(id, message.content) : {}),
        status: message.isError ? "failed" : "done",
        end: at,
      });
    },
  };

  return {
    /** 现在这一支：从最后一条往上走到头。 */
    pick(all) {
      const known = new Map(all.filter((one) => one.id && one.type !== "session").map((one) => [one.id, one]));
      const branch = [];
      for (let one = [...known.values()].at(-1); one; one = known.get(one.parentId)) {
        branch.push(one);
        // 坏了的记录里绕成一圈的，走到走过的为止
        known.delete(one.id);
      }
      return branch.reverse();
    },

    add(entry) {
      if (!entry.id || entry.type === "session") return true;
      // 回到前面另起了一支
      if (last !== undefined && entry.parentId !== last) return false;
      last = entry.id;
      const at = Date.parse(entry.timestamp) || 0;
      if (entry.type === "model_change") tell({ model: `${entry.provider}/${entry.modelId}` });
      else if (entry.type === "thinking_level_change") tell({ effort: entry.thinkingLevel });
      else if (entry.type === "compaction") items.put({ id: entry.id, turn, at, status: "done", kind: "notice", text: "已压缩对话" });
      else if (entry.type === "message" && Object.hasOwn(messages, entry.message?.role)) messages[entry.message.role](entry, at);
      return true;
    },
  };
}

/** 各份记录的标题，定了就不变。 */
const titles = new Map();

/** 一份记录的标题：第一句话的开头。还没说话的是空的。 */
async function title(file) {
  if (!titles.has(file)) {
    for await (const { message } of entries(file, FROM_USER)) {
      if (message?.role !== "user") continue;
      titles.set(file, textOf(message.content).trim().split("\n")[0].slice(0, 80));
      break;
    }
  }
  return titles.get(file) ?? "";
}

/** 一份记录里人最后说的几句话（各取第一行），早的在前。只看末尾一段。 */
function said(file, count) {
  return peek(file, 512 * 1024, { end: true, only: FROM_USER })
    .filter(({ message }) => message?.role === "user")
    .map(({ message }) => textOf(message.content).trim().split("\n")[0])
    .filter(Boolean)
    .slice(-count);
}

module.exports = { image, reader, said, title };
