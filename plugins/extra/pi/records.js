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

const fs = require("node:fs");

const PAGE = 200;
const OUTPUT_MAX = 64 * 1024;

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

/** 内容里的图，编号是 `<这一条的 id>#<第几张>`。只写编号和格式，要看时再取（[image]）。 */
function imagesOf(id, content) {
  const images = (Array.isArray(content) ? content : []).filter((part) => part.type === "image");
  return images.length > 0 ? { images: images.map((part, index) => ({ id: `${id}#${index}`, mime: part.mimeType ?? "" })) } : {};
}

/** 记录里的一张图；没有是 null。 */
function image(file, id) {
  const [, entry, index] = /^(.*)#(\d+)$/.exec(id) ?? [];
  if (!entry) return null;
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    if (!line.includes(entry)) continue;
    try {
      const row = JSON.parse(line);
      const part = row.id === entry && row.message.content.filter((part) => part.type === "image")[index];
      if (part) return { mime: part.mimeType ?? "", data: part.data };
    } catch {
      // 没写完的行
    }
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

/** 一份记录文件读成条目。读过的记着，文件没变不重读。 */
class Book {
  constructor(file) {
    this.file = file;
    this.stamp = "";
    this.generation = 1;
    // 每次读到变化加一；条目记着自己是哪一次变的
    this.epoch = 0;
    this.items = [];
    this.info = {};
    this.infoChanged = 0;
    this.open = false;
    this.gone = false;
  }

  refresh() {
    let stat;
    try {
      stat = fs.statSync(this.file);
    } catch {
      this.gone = this.stamp !== "";
      return;
    }
    this.gone = false;
    const stamp = `${stat.size}:${stat.mtimeMs}`;
    if (stamp === this.stamp) return;
    let text;
    try {
      text = fs.readFileSync(this.file, "utf8");
    } catch {
      return;
    }
    this.stamp = stamp;
    // 没写完的最后一行下次再读
    const lines = text.split("\n");
    if (!text.endsWith("\n")) lines.pop();
    const entries = [];
    for (const line of lines) {
      if (line.trim() === "") continue;
      try {
        entries.push(JSON.parse(line));
      } catch {
        // 读到一半的行
      }
    }
    this.build(entries);
  }

  build(entries) {
    // 现在这一支：从最后一条往上走到头
    const byId = new Map(entries.filter((entry) => entry.id).map((entry) => [entry.id, entry]));
    const branch = [];
    for (let entry = entries.findLast((one) => one.id); entry; entry = byId.get(entry.parentId)) branch.unshift(entry);

    const items = [];
    const calls = new Map();
    const info = { turn: 0 };
    let turn = 0;
    let began = 0;
    let open = false;
    const close = (at, stop) => {
      items.push({ id: `t${turn}`, turn, at, end: at, status: "done", kind: "turn", ms: Math.max(0, at - began), stop });
      open = false;
    };
    for (const entry of branch) {
      const at = Date.parse(entry.timestamp) || 0;
      if (entry.type === "model_change") info.model = `${entry.provider}/${entry.modelId}`;
      else if (entry.type === "thinking_level_change") info.effort = entry.thinkingLevel;
      else if (entry.type === "compaction") items.push({ id: entry.id, turn, at, status: "done", kind: "notice", text: "已压缩对话" });
      if (entry.type !== "message") continue;
      const message = entry.message ?? {};
      if (message.role === "user") {
        // 上一轮没写完就说了下一句（被打断的）
        if (open) close(at, "interrupted");
        turn += 1;
        began = at;
        open = true;
        items.push({ id: entry.id, turn, at, status: "done", kind: "user", text: textOf(message.content), ...imagesOf(entry.id, message.content) });
      } else if (message.role === "assistant") {
        (message.content ?? []).forEach((part, index) => {
          const id = `${entry.id}.${index}`;
          if (part.type === "thinking" && part.thinking) items.push({ id, turn, at, status: "done", kind: "reasoning", text: part.thinking });
          else if (part.type === "text" && part.text) items.push({ id, turn, at, status: "done", kind: "assistant", text: part.text });
          else if (part.type === "toolCall") {
            const item = { id: part.id ?? id, turn, at, status: "running", ...toolBody(String(part.name ?? ""), part.arguments) };
            calls.set(part.id, item);
            items.push(item);
          }
        });
        info.turn = turn;
        if (message.usage?.totalTokens) info.context = { used: message.usage.totalTokens, max: 0 };
        const end = message.timestamp && message.durationMs ? message.timestamp + message.durationMs : at;
        switch (message.stopReason) {
          case "toolUse":
            break;
          case "aborted":
            close(end, "interrupted");
            break;
          case "error":
            items.push({ id: `${entry.id}.error`, turn, at: end, status: "failed", kind: "error", text: String(message.errorMessage ?? "") });
            close(end, "error");
            break;
          default:
            close(end, "done");
        }
      } else if (message.role === "toolResult") {
        const item = calls.get(message.toolCallId);
        if (!item) continue;
        item.output = clip(textOf(message.content));
        if (item.kind === "tool") Object.assign(item, imagesOf(entry.id, message.content));
        item.status = message.isError ? "failed" : "done";
        item.end = at;
      }
    }
    // 被打断的这一轮里没等到结果的调用
    if (!open) for (const item of calls.values()) if (item.status === "running") item.status = "stopped";

    // 和上次比：哪几条变了；前面的条目对不上了（回到前面另起了一支）就换一代
    this.epoch += 1;
    const before = new Map(this.items.map((entry) => [entry.rec.id, entry]));
    const kept = this.items.every((entry, index) => items[index]?.id === entry.rec.id);
    if (!kept) {
      this.generation += 1;
      before.clear();
    }
    this.items = items.map((item) => {
      const text = JSON.stringify(item);
      const old = before.get(item.id);
      if (old && old.text === text) return old;
      return { rec: { ...item, rev: (old?.rec.rev ?? 0) + 1 }, text, changed: this.epoch };
    });
    if (JSON.stringify(info) !== JSON.stringify(this.info)) {
      this.info = info;
      this.infoChanged = this.epoch;
    }
    this.open = open;
  }

  /** `records.read` 的回答。`boot` 是这个进程的记号：进程重起以后旧的游标都不认。 */
  answer(boot, ask) {
    const gen = `${boot}-${this.generation}`;
    const out = { state: "ok", gen, items: [], tail: "", head: "", more_before: false, open_turn: this.open };
    if (this.gone) return { ...out, state: "gone" };
    const entries = this.items;
    const limit = ask.limit > 0 ? Math.min(ask.limit, 2000) : PAGE;
    const mode = ask.mode ?? "open";
    if (mode === "open") {
      const start = Math.max(0, entries.length - limit);
      out.items = entries.slice(start).map((entry) => entry.rec);
      out.head = String(start);
      out.tail = `${this.epoch}:${start}`;
      out.more_before = start > 0;
      out.info = this.info;
    } else if (ask.gen !== gen) {
      // 这一代没了：只回现在的代次，kuaid 看到对不上会重新 open
    } else if (mode === "tail") {
      const [epoch, floor] = String(ask.tail ?? "").split(":").map(Number);
      if (!Number.isInteger(epoch) || !Number.isInteger(floor) || floor > entries.length) return { ...out, state: "cursor" };
      out.items = entries.slice(floor).filter((entry) => entry.changed > epoch).map((entry) => entry.rec);
      out.tail = `${this.epoch}:${floor}`;
      if (this.infoChanged > epoch) out.info = this.info;
    } else {
      const start = Number(ask.head);
      if (!Number.isInteger(start) || start > entries.length) return { ...out, state: "cursor" };
      const from = Math.max(0, start - limit);
      out.items = entries.slice(from, start).map((entry) => entry.rec);
      out.head = String(from);
      out.more_before = from > 0;
    }
    return out;
  }
}

/** 一份记录的标题：第一句话的开头。 */
function title(file) {
  let handle;
  try {
    handle = fs.openSync(file, "r");
    const buffer = Buffer.alloc(256 * 1024);
    const read = fs.readSync(handle, buffer, 0, buffer.length, 0);
    for (const line of buffer.subarray(0, read).toString("utf8").split("\n")) {
      if (!line.includes('"role":"user"')) continue;
      try {
        return textOf(JSON.parse(line).message.content).trim().split("\n")[0].slice(0, 80);
      } catch {
        // 第一句话太长、没读全
      }
    }
  } catch {
    // 读不了的没有标题
  } finally {
    if (handle !== undefined) fs.closeSync(handle);
  }
  return "";
}

/** 一份记录里人最后说的几句话（各取第一行），早的在前。只读文件末尾一段。 */
function said(file, count) {
  let handle;
  const found = [];
  try {
    handle = fs.openSync(file, "r");
    const size = fs.fstatSync(handle).size;
    const buffer = Buffer.alloc(Math.min(size, 512 * 1024));
    const read = fs.readSync(handle, buffer, 0, buffer.length, size - buffer.length);
    for (const line of buffer.subarray(0, read).toString("utf8").split("\n")) {
      if (!line.includes('"role":"user"')) continue;
      try {
        const text = textOf(JSON.parse(line).message.content).trim().split("\n")[0];
        if (text) found.push(text);
      } catch {
        // 从半行开始读的
      }
    }
  } catch {
    // 读不了的当没有
  } finally {
    if (handle !== undefined) fs.closeSync(handle);
  }
  return found.slice(-count);
}

module.exports = { Book, image, said, title };
