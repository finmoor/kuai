// 读 CodeBuddy Code 存的会话记录（一行一条 JSON），出对话的条目。
//
// 记录的写法（2.191.3 上核对过）：
//
// - `message`：`role` 是 `user`（`content` 里 `input_text`）、`assistant`（`output_text`）。在程序里运行的命令
//   （`/model`、`/clear`）也记成 `user`，内容是 `<command-name>`、`<local-command-stdout>`、
//   `<system-reminder …>`，不算人说的话。
// - `reasoning`（`rawContent` 里是想的过程）、`function_call`（`callId`、`name`、`arguments` 是一段 JSON）、
//   `function_call_result`（`status`：`completed`、`incomplete`）。
// - `turn-metrics`：一轮做完了。人拒绝了一次调用，这一轮就停下，没有这一条。
// - 默认的工具模式下，模型调的是 `REPL`：一段调 `Bash`、`Write` 这些的代码；结果里 `replToolCalls` 列着实际
//   调了哪几个。
"use strict";

const { peek } = require("./jsonl.js");

const OUTPUT_MAX = 64 * 1024;
// 程序自己记的、不是人说的话
const LOCAL = /^<(command-name|command-message|command-args|local-command-stdout|local-command-stderr|system-reminder)\b/;
const DECLINED = /^The user (declined|doesn't want)/;

function clip(text) {
  return text.length > OUTPUT_MAX ? text.slice(text.length - OUTPUT_MAX) : text;
}

function textOf(content, type) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .filter((part) => part.type === type && typeof part.text === "string")
    .map((part) => part.text)
    .join("\n");
}

/** 人说的话；程序自己记的那几种是 null。 */
function said(entry) {
  if (entry.type !== "message" || entry.role !== "user") return null;
  const text = textOf(entry.content, "input_text").trim();
  if (text === "" || LOCAL.test(text)) return null;
  return text;
}

function parse(json) {
  try {
    const value = JSON.parse(json);
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

function diffLines(before, after) {
  return [...String(before ?? "").split("\n").map((line) => `-${line}`), ...String(after ?? "").split("\n").map((line) => `+${line}`)];
}

/** 一次工具调用 → 条目的内容。工具名和参数同 Claude Code 的写法。 */
function toolBody(name, args) {
  const target = String(args.file_path ?? args.path ?? args.notebook_path ?? "");
  switch (name.toLowerCase()) {
    case "bash":
      return { kind: "command", command: String(args.command ?? ""), ...(args.description ? { detail: String(args.description) } : {}), output: "" };
    case "read":
      return { kind: "tool", class: "read", name, target, detail: args.offset ? `${args.offset}+${args.limit ?? ""}` : "", output: "" };
    case "glob":
    case "ls":
      return { kind: "tool", class: "list", name, target: String(args.pattern ?? target), detail: args.pattern ? target : "", output: "" };
    case "grep":
      return { kind: "tool", class: "search", name, target: String(args.pattern ?? ""), detail: target, output: "" };
    case "webfetch":
      return { kind: "tool", class: "fetch", name, target: String(args.url ?? ""), output: "" };
    case "websearch":
      return { kind: "tool", class: "web", name, target: String(args.query ?? ""), output: "" };
    case "task":
    case "agent":
      return { kind: "tool", class: "agent", name, target: String(args.description ?? ""), detail: String(args.subagent_type ?? ""), output: "" };
    case "write": {
      const lines = String(args.content ?? "").split("\n");
      return {
        kind: "edit",
        files: [{ path: target, op: "add", hunks: [{ old_start: 0, new_start: 1, lines: lines.map((line) => `+${line}`) }], added: lines.length, removed: 0 }],
        output: "",
      };
    }
    case "edit":
    case "multiedit": {
      const edits = Array.isArray(args.edits) ? args.edits : [{ old_string: args.old_string, new_string: args.new_string }];
      const hunks = edits.map((edit) => ({ old_start: 0, new_start: 0, lines: diffLines(edit.old_string, edit.new_string) }));
      const count = (sign) => hunks.reduce((sum, hunk) => sum + hunk.lines.filter((line) => line.startsWith(sign)).length, 0);
      return { kind: "edit", files: [{ path: target, op: "update", hunks, added: count("+"), removed: count("-") }], output: "" };
    }
    default:
      return { kind: "tool", class: name.startsWith("mcp__") ? "mcp" : "other", name, target, input: JSON.stringify(args), output: "" };
  }
}

/**
 * `REPL` 的那段代码只调了一个工具（`return await Bash({ command: "…" });`）：工具名和参数。参数是 JS 的写法，
 * 键补上引号以后读得出的才算；读不出、调了几个的是 null。
 */
function single(code) {
  const found = /^\s*(?:return\s+)?(?:await\s+)?([A-Z]\w*)\(\s*(\{[\s\S]*\})\s*\)\s*;?\s*$/.exec(code);
  if (!found) return null;
  try {
    const args = JSON.parse(found[2].replace(/([{,]\s*)([A-Za-z_]\w*)\s*:/g, '$1"$2":'));
    return args && typeof args === "object" ? { name: found[1], args } : null;
  } catch {
    return null;
  }
}

function callBody(name, args) {
  if (name !== "REPL") return toolBody(name, args);
  const code = String(args.code ?? "");
  const inner = single(code);
  if (inner) return toolBody(inner.name, inner.args);
  return { kind: "tool", class: "other", name, target: String(args.description ?? ""), input: code, output: "" };
}

/**
 * 调用的结果里给人看的字。直接调的工具：程序自己画的那一段（`renderer`），没有就是交给模型的原文；`REPL` 的是
 * `{"result": …, "stdout": …, "stderr": …}`。
 */
function resultText(entry) {
  const raw = typeof entry.output === "string" ? entry.output : String(entry.output?.text ?? "");
  if (entry.name !== "REPL") {
    const shown = entry.providerData?.toolResult?.renderer;
    // 带颜色的转义序列去掉
    return shown?.type === "text" && typeof shown.value === "string" ? shown.value.replace(/\u001b\[[0-9;]*m/g, "") : raw;
  }
  let value;
  try {
    value = JSON.parse(raw);
  } catch {
    return raw;
  }
  if (!value || typeof value !== "object") return raw;
  const parts = [];
  const add = (text) => {
    if (typeof text === "string" && text.trim() !== "") parts.push(text.replace(/\n$/, ""));
  };
  const result = value.result;
  if (typeof result === "string") add(result);
  else if (result && typeof result === "object" && ("stdout" in result || "stderr" in result)) {
    add(result.stdout);
    add(result.stderr);
  } else if (result !== undefined && result !== null) add(JSON.stringify(result, null, 2));
  add(value.stdout);
  add(value.stderr);
  return parts.join("\n");
}

/** 从头读一份记录的，见 jsonl.js 的 `Book`。 */
function reader(items) {
  // 调用的编号 → 条目的编号；还没等到结果的几条
  const calls = new Map();
  const waiting = new Set();
  let turn = 0;
  let began = 0;

  const tell = (more) => {
    items.info = { turn: 0, ...items.info, ...more };
  };
  tell({});

  const close = (at, stop, ms) => {
    items.put({ id: `t${turn}`, turn, at, end: at, status: "done", kind: "turn", ms: ms ?? Math.max(0, at - began), stop });
    items.open = false;
    // 停下的这一轮里没等到结果的调用
    for (const id of waiting) items.put({ ...items.get(id), status: "stopped" });
    waiting.clear();
  };

  const kinds = {
    message(entry, at) {
      if (entry.role === "user") {
        const text = said(entry);
        if (text === null) return;
        // 上一轮没写完就说了下一句（被打断的）
        if (items.open) close(at, "interrupted");
        turn += 1;
        began = at;
        items.open = true;
        items.put({ id: entry.id, turn, at, status: "done", kind: "user", text });
      } else if (entry.role === "assistant") {
        const text = textOf(entry.content, "output_text");
        if (text) items.put({ id: entry.id, turn, at, status: "done", kind: "assistant", text });
        const used = entry.providerData?.usage?.totalTokens;
        tell({ turn, ...(used ? { context: { used, max: 0 } } : {}) });
      }
    },

    reasoning(entry, at) {
      const text = textOf(entry.rawContent, "reasoning_text");
      if (text) items.put({ id: entry.id, turn, at, status: "done", kind: "reasoning", text });
    },

    function_call(entry, at) {
      items.put({ id: entry.id, turn, at, status: "running", ...callBody(String(entry.name ?? ""), parse(entry.arguments)) });
      calls.set(entry.callId, entry.id);
      waiting.add(entry.id);
      tell({ turn });
    },

    function_call_result(entry, at) {
      const call = calls.get(entry.callId);
      if (call === undefined) return;
      waiting.delete(call);
      const raw = typeof entry.output === "string" ? entry.output : String(entry.output?.text ?? "");
      const declined = entry.status !== "completed" && DECLINED.test(raw);
      const status = entry.status === "completed" ? "done" : declined ? "declined" : "failed";
      items.put({ ...items.get(call), output: declined ? "" : clip(resultText(entry)), status, end: at });
      // 人拒绝了：这一轮就停下
      if (declined && items.open) close(at, "interrupted");
    },

    "turn-metrics"(entry, at) {
      if (items.open) close(at, "done", Number(entry.durationMs) || undefined);
    },
  };

  return {
    add(entry) {
      const model = entry.providerData?.model;
      if (typeof model === "string" && model) tell({ model });
      if (Object.hasOwn(kinds, entry.type)) kinds[entry.type](entry, Number(entry.timestamp) || 0);
    },
  };
}

/** 一份记录的标题：程序起的（`ai-title`），没有就是第一句话的开头。没说过话的是空的。 */
function title(file) {
  let first = "";
  let named = "";
  for (const entry of peek(file, 256 * 1024)) {
    if (entry.type === "ai-title" && typeof entry.aiTitle === "string") named = entry.aiTitle;
    else if (!first) first = (said(entry) ?? "").split("\n")[0];
  }
  return (named || first).slice(0, 80);
}

module.exports = { callBody, reader, said, single, title };
