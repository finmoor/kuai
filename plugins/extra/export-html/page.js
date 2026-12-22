// 对话 → 一个网页文件。样式写在里面，没有脚本，不引用外面的东西，断网也能看；思考、命令和工具的输出折叠着。
"use strict";

const fs = require("node:fs");
const path = require("node:path");

const { code, escape, markdown } = require("./markdown.js");

const STYLE = fs.readFileSync(path.join(__dirname, "page.css"), "utf8");
/** 对比不超过这么多行的展开着 */
const OPEN = 30;

/** 页面上的字：中文、英文。 */
const WORDS = {
  program: ["程序", "Program"],
  cwd: ["目录", "Directory"],
  host: ["主机", "Host"],
  when: ["导出时间", "Exported"],
  you: ["你", "You"],
  reply: ["回复", "Reply"],
  thinking: ["思考", "Thinking"],
  plan: ["计划", "Plan"],
  todos: ["待办", "To-dos"],
  image: ["图片", "Image"],
  error: ["出错", "Error"],
  exit: ["退出码", "Exit code"],
  read: ["读取", "Read"],
  list: ["列出", "List"],
  search: ["搜索", "Search"],
  web: ["搜索网页", "Web search"],
  fetch: ["打开网页", "Open web page"],
  agent: ["子任务", "Subtask"],
  add: ["新建", "Create"],
  update: ["修改", "Change"],
  delete: ["删除", "Delete"],
  move: ["移动", "Move"],
  failed: ["失败", "Failed"],
  declined: ["已拒绝", "Rejected"],
  stopped: ["已停止", "Stopped"],
};

const firstLine = (text) => text.trim().split("\n", 1)[0];
const block = (text) => (text.trim() ? code(text.replace(/\n+$/, "")) : "");

/** 毫秒数 → 主机当地的 `2026-12-22 10:30`。 */
function clock(ms) {
  const at = new Date(ms);
  const two = (n) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}`;
}

/** 一段对比：每行开头是 `+`、`-` 或空格。 */
function diff(hunks) {
  const line = (text) => `<span class="${{ "+": "add", "-": "del" }[text[0]] ?? "same"}">${escape(text)}</span>`;
  const parts = hunks.map((hunk) => hunk.lines.map(line).join(""));
  return parts.length > 0 ? `<pre class="diff">${parts.join('<span class="gap">⋯</span>')}</pre>` : "";
}

/** 对话 → 网页。 */
function page({ meta, items, by }) {
  const say = (word) => WORDS[word][by.lang === "en" ? 1 : 0];
  const dim = (text) => (text ? ` <span class="dim">${escape(text)}</span>` : "");
  const bad = (text) => ` <span class="bad">${escape(text)}</span>`;
  const mark = (item) => (["failed", "declined", "stopped"].includes(item.status) ? bad(say(item.status)) : "");
  const pictures = (images = []) => images.map((image) => `<p class="note">[${say("image")}${image.name ? ` ${escape(image.name)}` : ""}]</p>`).join("");
  /** 一步：标题一行，有内容的能展开 */
  const step = (head, body, open) => (body ? `<details${open ? " open" : ""}><summary>${head}</summary>${body}</details>` : `<div>${head}</div>`);

  /** 一条写成几步；不是步骤的回 null。 */
  function steps(item) {
    switch (item.kind) {
      case "reasoning":
        return item.text.trim() ? [step(say("thinking"), `<div>${markdown(item.text)}</div>`)] : [];
      case "command": {
        const line = firstLine(item.command);
        const whole = item.command.trim() === line ? "" : block(item.command);
        const left = item.exit ? bad(`${say("exit")} ${item.exit}`) : mark(item);
        return [step(`<code>$ ${escape(line)}</code>${dim(item.detail)}${left}`, whole + block(item.output ?? ""))];
      }
      case "edit": {
        const files = item.files.map((file) => {
          const lines = file.hunks.reduce((sum, hunk) => sum + hunk.lines.length, 0);
          const to = file.to ? ` → <code>${escape(file.to)}</code>` : "";
          const count = file.added + file.removed > 0 ? dim(`+${file.added} −${file.removed}`) : "";
          return step(`${say(file.op in WORDS ? file.op : "update")} <code>${escape(file.path)}</code>${to}${count}${mark(item)}`, diff(file.hunks), lines <= OPEN);
        });
        // 没改成：程序说的原因
        return item.output?.trim() ? [...files, step(bad(firstLine(item.output)).trim(), block(item.output))] : files;
      }
      case "tool": {
        const title = item.class in WORDS ? say(item.class) : escape(item.name);
        const target = item.target ? ` <code>${escape(firstLine(item.target))}</code>` : "";
        const inside = (item.sub?.steps ?? []).flatMap((one) => steps(one) ?? []).join("");
        const input = item.class in WORDS ? "" : block(item.input ?? "");
        return [step(`${title}${target}${dim(item.detail)}${mark(item)}`, input + (inside && `<div class="steps">${inside}</div>`) + block(item.output ?? "") + pictures(item.images))];
      }
      case "todo": {
        const lines = item.todos.map((todo) => `<li>${{ done: "☑", active: "▸" }[todo.state] ?? "☐"} ${escape(todo.text)}</li>`);
        return [step(say("todos"), `<ul>${lines.join("")}</ul>`)];
      }
      default:
        return null;
    }
  }

  /** 不是步骤的那些。 */
  function words(item) {
    switch (item.kind) {
      case "assistant":
        return markdown(item.text);
      case "plan":
        return `<div class="plan"><p class="note">${say("plan")}</p>${markdown(item.text)}</div>`;
      case "notice":
        return item.text.trim() && `<p class="note">${escape(item.text)}</p>`;
      case "error":
        return `<p class="bad">${say("error")}: ${escape(item.text)}</p>`;
      case "turn":
        return item.outcome === "stopped" ? `<p class="note">${say("stopped")}</p>` : "";
      default:
        return "";
    }
  }

  const out = [];
  let speaker = "";
  let open = false;
  const close = () => {
    if (open) out.push("</div>");
    open = false;
  };
  const speak = (who, at) => {
    if (speaker === who) return;
    close();
    speaker = who;
    const name = who === "you" ? say("you") : escape(meta.program || say("reply"));
    out.push(`<h2>${name}${at ? `<time>${clock(at)}</time>` : ""}</h2>`);
  };
  for (const item of items) {
    if (item.kind === "user") {
      close();
      speak("you", item.at);
      out.push(`${item.text.trim() ? `<div class="said">${escape(item.text.trim())}</div>` : ""}${pictures(item.images)}`);
      continue;
    }
    const found = steps(item);
    const html = found ? found.join("\n") : words(item);
    if (!html) continue;
    speak("program", item.at);
    // 连着的几步放进一个框
    if (found && !open) out.push('<div class="steps">');
    if (!found) close();
    open = Boolean(found);
    out.push(html);
  }
  close();

  const facts = [
    ["program", [meta.program, meta.model].filter(Boolean).join(" · ")],
    ["cwd", meta.cwd],
    ["host", meta.host],
    ["when", meta.when],
  ].filter(([, value]) => value);
  // 不许脚本、不许连外面：正文里混进什么也做不了事
  return `<!doctype html>
<html lang="${by.lang === "en" ? "en" : "zh-CN"}">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escape(meta.title)}</title>
<style>
${STYLE}</style>
</head>
<body>
<header>
<h1>${escape(meta.title)}</h1>
<dl>${facts.map(([word, value]) => `<dt>${say(word)}</dt><dd>${escape(value)}</dd>`).join("")}</dl>
</header>
<main>
${out.join("\n")}
</main>
</body>
</html>
`;
}

module.exports = { page };
