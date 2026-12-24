// 认画面：一屏字 → 现在是哪种界面。纯函数，样本在 samples/ 里。
//
// CodeBuddy Code 的界面（2.191.3）从下往上：状态行（`模型 思考深度 · ← for agents · ? for shortcuts`，右边
// 是权限模式）、横线、输入框（`> ` 开头）、横线；干活时输入框上面有转圈的一行（`✶ Waking… (3s · …)`）。
// 要人确认时输入框换成一个方框：`Confirm`、要做的事、`Are you sure you want to do this?`、编了号的选项。
// 选模型（`/model`）、思考深度（`/effort`）这些面板也把输入框换掉，最底下一行写着按键。
"use strict";

const crypto = require("node:crypto");

const RULE = /^─{20,}$/;
const EFFORTS = ["minimal", "low", "medium", "high", "xhigh", "max", "ultracode"];
// 状态行右边的权限模式 → 统一的五个
const MODES = [
  [/bypass permissions on/, "full"],
  [/accept edits on/, "edits"],
  [/auto mode on/, "auto"],
  [/plan mode on/, "plan"],
];
// 程序把贴进去的长文字折成的记号：`[Pasted text #1: 30 lines]`
const FOLDED = /\[Pasted text #\d+: (\d+) lines\]/;
// 转圈的那一行：顶格一个符号、英文的动词、`…`，后面可以带括号里的计时
const SPINNER = /^([^\sA-Za-z0-9●└>│─✔∴╭╰]) ([A-Za-z][A-Za-z -]{0,40})…(?: \((.*)\))?$/;
// 面板最底下的按键提示
const KEYS = /\besc to (exit|cancel|close)\b|\benter to (apply|confirm|select)\b/i;
const BANNER = /CodeBuddy Code v\d/;
// 输入框、方框最多看这么多行
const DRAFT_ROWS = 20;
const BOX_ROWS = 40;
/** 确认框的标题说的是要批准什么 */
const ABOUT = { "Bash command": "command", "Edit file": "edit", "Create file": "edit", "Overwrite file": "edit", "Fetch": "web" };

function mark(parts) {
  return crypto.createHash("sha256").update(parts.join("\u0000")).digest("hex").slice(0, 16);
}

/** 第 `top` 行以上都不依据（对话在往上滚）。 */
function above(top) {
  return top > 0 ? [[0, top - 1]] : [];
}

/** 状态行：`deepseek-v4.1-flash high · ← for agents · ? for shortcuts        ⏵⏵ accept edits on (…)`。 */
function status(text) {
  const [name, level] = text.trim().split(" · ")[0].split(/\s{2,}/)[0].split(" ");
  if (!name || !/^[\w.:/-]+$/.test(name) || !/[a-z]/i.test(name)) return {};
  const mode = MODES.find(([pattern]) => pattern.test(text))?.[1] ?? "supervised";
  return { model: name, ...(EFFORTS.includes(level) ? { effort: level } : {}), mode };
}

/**
 * 要人确认：屏幕最底下是编了号的选项（`> 1. Yes`、`  2. …`），上面一行问话，再上面是要做的事。两种画法：
 * 画在方框里的（`Confirm`、工具名、参数），和两条横线之间的（`Bash command`、命令、说明）。
 */
function confirm(rows, end) {
  let last = end - 1;
  const boxed = /^╰─+╯?$/.test(rows[last]);
  if (boxed) last--;
  // 框里的去掉两边的竖线；不带框的每行前面多一个空格
  const inner = (text) => (boxed ? text.replace(/^│ ?/, "").replace(/\s*│$/, "") : text.replace(/^ /, ""));
  const within = (row) => row >= 0 && (!boxed || rows[row].startsWith("│"));
  let row = last;
  while (within(row) && inner(rows[row]).trim() === "") row--;
  const options = [];
  for (; within(row); row--) {
    const found = /^(>| ) (\d)\. (.+)$/.exec(inner(rows[row]));
    if (!found) break;
    options.unshift({ pointed: found[1] === ">", key: found[2], label: found[3].trim() });
  }
  if (options.length < 2 || options.filter((option) => option.pointed).length !== 1) return null;
  while (within(row) && inner(rows[row]).trim() === "") row--;
  if (!within(row)) return null;
  const question = inner(rows[row]).trim();
  row--;
  // 问话上面：要做的事，到框的上边（带框的）或再上面一条横线（不带框的）为止
  const floor = Math.max(0, row - BOX_ROWS);
  const subject = [];
  let top = -1;
  if (boxed) {
    for (; row >= floor; row--) {
      if (/^╭─+╮?$/.test(rows[row])) {
        top = row;
        break;
      }
      if (!rows[row].startsWith("│")) break;
      subject.unshift(inner(rows[row]).trim());
    }
  } else {
    while (row >= floor && rows[row].trim() === "") row--;
    if (row < floor || !RULE.test(rows[row])) return null;
    for (row--; row >= floor; row--) {
      if (RULE.test(rows[row])) {
        top = row;
        break;
      }
      subject.unshift(inner(rows[row]).trim());
    }
  }
  const body = subject.filter((text) => text !== "");
  if (body[0] === "Confirm") body.shift();
  const choices = [];
  for (const option of options) {
    // 选项后面括号里写的是快捷键
    const label = option.label.replace(/\s*\((shift \+ tab|escape|esc)\)$/i, "");
    const lower = label.toLowerCase();
    let kind = "other";
    if (/^yes\b.*(session|don't ask again)/.test(lower)) kind = "session";
    // 只有头一个「Yes」是批准这一次，再来的照它的原话显示
    else if (lower.startsWith("yes")) kind = choices.some((choice) => choice.kind === "allow") ? "other" : "allow";
    else if (lower.startsWith("no")) kind = "deny";
    const same = choices.filter((choice) => choice.kind === kind).length;
    choices.push({
      id: same === 0 ? kind : `${kind}${same + 1}`,
      kind,
      label,
      key: option.key,
      ...(option.pointed ? { selected: true } : {}),
      ...(kind === "session" ? { scope: label } : {}),
    });
  }
  // 上边在屏幕上才读得全要做的事
  const complete = top >= 0;
  return {
    noise: above(complete ? top : Math.max(row, 0)),
    screen: "ask",
    busy: "no",
    can_send: false,
    draft: { state: "unknown" },
    ask: {
      state: complete ? "present" : "unknown",
      ...(complete ? { mark: mark([question, ...body, "\u0001", ...options.map((option) => option.label)]) } : {}),
      kind: "approve",
      title: body[0] ?? question,
      detail: body.length > 1 ? body.slice(1).join("\n") : question,
      ...(body.length > 1 ? { body: body.slice(1) } : {}),
      complete,
      ...(ABOUT[body[0]] ? { about: ABOUT[body[0]] } : {}),
      choices,
    },
  };
}

/** 选模型的面板里的一行：`❯ deepseek-v4.1-flash  ✔    0.11x    ← High →         1M`。 */
function modelRow(text) {
  const found = /^ ([❯↑↓ ]) (\S+)\s+(✔\s+)?\d+(?:\.\d+)?x\s/.exec(text);
  if (!found) return null;
  return { id: found[2], label: found[2], ...(found[1] === "❯" ? { pointed: true } : {}), ...(found[3] ? { current: true } : {}) };
}

/**
 * 选模型的面板里指着的那一行能左右调思考深度（`← High →`）：出成一排档位、指着现在这一档。这个模型有哪几档
 * 屏幕上看不出，照从低到高全列上；kuaid 照位置挪，挪不到的就是没有。
 */
function effortOf(rows) {
  const now = /^ ❯ .*← (\w+) →/.exec(rows.find((text) => text.startsWith(" ❯ ")) ?? "")?.[1].toLowerCase();
  if (!now || !EFFORTS.includes(now)) return null;
  const options = EFFORTS.map((id) => ({ id, label: id, ...(id === now ? { pointed: true } : {}) }));
  return { id: "effort", options, prev: "left", next: "right", apply: "enter" };
}

/** 换模型、思考深度的面板：kuaid 替人换的时候照它挪。 */
function panel(rows, top, hintRow) {
  const inside = rows.slice(top, hintRow);
  if (inside.some((text) => /^ Select Model\s+Global\s+Session/.test(text))) {
    // 分两页：全局（以后的会话都用）、本会话。先切到本会话那一页
    if (inside.some((text) => /for all future sessions/.test(text))) {
      return { id: "model-scope", options: [{ id: "global", label: "Global", pointed: true }, { id: "session", label: "Session" }], prev: "tab", next: "tab", apply: "tab" };
    }
    if (!inside.some((text) => /for this session only/.test(text))) return null;
    const options = inside.map(modelRow).filter(Boolean);
    if (options.length < 2 || options.filter((option) => option.pointed).length !== 1) return null;
    const effort = effortOf(inside);
    return { id: "model", options, prev: "up", next: "down", apply: "enter", ...(effort ? { also: [effort] } : {}) };
  }
  return null;
}

function view(screen) {
  const rows = screen.lines.map((line) => line.text.trimEnd());
  const unknown = { screen: "unknown", busy: "unknown", can_send: false };
  let end = rows.length;
  while (end > 0 && rows[end - 1].trim() === "") end--;
  if (end === 0) return { ...unknown, screen: "starting" };

  const asked = confirm(rows, end);
  if (asked) return asked;

  // 输入框：下面那条横线以下只有状态行（和一行临时的提示），上面那条横线的下一行以 `>` 开头
  let bottom = -1;
  for (let row = end - 1; row >= Math.max(0, end - 4); row--) {
    if (RULE.test(rows[row])) {
      bottom = row;
      break;
    }
  }
  let top = -1;
  if (bottom > 0) {
    for (let row = bottom - 1; row >= Math.max(0, bottom - DRAFT_ROWS - 1); row--) {
      if (RULE.test(rows[row])) {
        top = row;
        break;
      }
    }
  }
  if (top >= 0 && bottom - top >= 2 && rows[top + 1].startsWith(">")) {
    const first = screen.lines[top + 1];
    const typed = rows.slice(top + 1, bottom).map((text, index) => (index === 0 ? text.replace(/^> ?/, "") : text.replace(/^ {2}/, "")));
    // 程序给的建议（`Verify note.txt contents        ↵ send`，右边的提示是淡色的）不是人敲的字
    const ghost = typed.length === 1 && /\s{2,}↵ send$/.test(typed[0]) && (first.faint ?? 0) >= "↵ send".length;
    // 敲命令时右边淡色的参数提示（`/effort        [low | medium | …]`）也不是
    const hinted = !ghost && (first.faint ?? 0) > 0 && first.text.length - first.faint >= 2;
    if (hinted) typed[0] = first.text.slice(2, first.text.length - first.faint).trimEnd();
    const text = ghost ? "" : typed.join("\n").trim();
    const folded = FOLDED.exec(text);
    let draft;
    if (text === "") draft = { state: "empty" };
    else if (folded) draft = { state: "folded", lines: Number(folded[1]) };
    else draft = { state: "text", text, lines: typed.length };
    // 转圈的那一行在输入框上面几行里
    let working = null;
    for (let row = top - 1; row >= Math.max(0, top - 8) && !working; row--) working = SPINNER.exec(rows[row]);
    // 标题前面：干活时是转圈的盲文点阵
    const spinning = /^[\u2800-\u28FF]/.test(screen.title ?? "");
    const busy = Boolean(working) || spinning;
    const timing = working?.[3] ?? "";
    const secs = /(?:(\d+)m )?(\d+)s/.exec(timing);
    // 输入框上面最后一行是 `> /clear`：在程序里新开了对话
    let before = top - 1;
    while (before >= 0 && rows[before].trim() === "") before--;
    const cleared = before >= 0 && /^> \/(clear|new|reset)$/.test(rows[before]);
    return {
      noise: above(top),
      screen: "input",
      busy: busy ? "yes" : "no",
      // 干活时也收：排着，这一步做完交给模型
      can_send: true,
      draft,
      ...(busy
        ? {
            progress: {
              ...(secs ? { secs: Number(secs[1] ?? 0) * 60 + Number(secs[2]) } : {}),
              why: /compact/i.test(working?.[2] ?? "") ? "compact" : "work",
            },
          }
        : {}),
      ask: { state: "none", complete: false },
      status: status(rows[bottom + 1] ?? ""),
      ...(cleared ? { rebind: true } : {}),
    };
  }

  // 面板（选模型、思考深度、恢复会话）：有一行写着按键。提示在最底下，或在列表上面（恢复会话）
  let hintRow = -1;
  for (let row = end - 1; row >= Math.max(0, end - BOX_ROWS); row--) {
    if (KEYS.test(rows[row])) {
      hintRow = row;
      break;
    }
  }
  if (hintRow >= 0) {
    // 面板从上一条横线（或者敲的那条命令）下面开始
    let start = hintRow;
    while (start > 0 && !RULE.test(rows[start - 1]) && !/^> \//.test(rows[start - 1])) start--;
    const picker = panel(rows, start, hintRow);
    const named = rows.slice(start, end).find((text) => text.trim() !== "") ?? "";
    // 恢复会话的列表没有标题，第一行是表头
    const resuming = /^\s*Modified\s+Created\s+# Msg/.test(named);
    const title = picker ? "Select Model" : resuming ? "Resume Session" : named.trim().split(/\s{2,}/)[0].slice(0, 80);
    const { also, ...shown } = picker ?? {};
    return {
      noise: above(start),
      screen: "terminal",
      busy: "unknown",
      can_send: false,
      draft: { state: "unknown" },
      ask: {
        state: "present",
        mark: mark(["dialog", title]),
        kind: "dialog",
        title,
        complete: true,
        choices: /\besc to /i.test(rows[hintRow]) ? [{ id: "cancel", kind: "cancel", label: "", key: "esc" }] : [],
      },
      ...(picker ? { panel: shown } : {}),
      ...(also ? { panels: also } : {}),
      hint: rows[hintRow].trim(),
    };
  }
  // 开头那几行在、输入框还没画出来
  if (rows.slice(0, end).some((text) => BANNER.test(text))) return { ...unknown, screen: "starting" };
  return unknown;
}

module.exports = { view };
