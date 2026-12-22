// 预览 Jupyter 笔记本：转成 Markdown。说明照原样，代码、输出各是一段代码块；图片只写一句「图片」。
"use strict";

const fs = require("node:fs/promises");

const { codes, fail, serve } = require("./kuai.js");

/** 比这大的不读：里面多半全是图。 */
const FILE_MAX = 100 * 1024 * 1024;

/** 笔记本里的字：一整段，或一行一项。 */
const joined = (text) => (Array.isArray(text) ? text.join("") : String(text ?? ""));

/** 终端里打印的：去掉颜色；进度条反复回到行首重写的，只留最后写的。 */
const printed = (text) => joined(text).replace(/\u001b\[[0-9;?]*[A-Za-z]/g, "").replace(/\r\n/g, "\n").replace(/[^\n]*\r/g, "");

/** 一段代码块：围栏比里面最长的一串反引号多一个。 */
function fenced(lang, text) {
  const longest = Math.max(2, ...(text.match(/`+/g) ?? []).map((run) => run.length));
  const fence = "`".repeat(longest + 1);
  return `${fence}${lang}\n${text.replace(/\n+$/, "")}\n${fence}`;
}

/** 一格代码的一份输出，写成一段；是图的回 null。 */
function output(one) {
  if (one.output_type === "stream") return fenced("", printed(one.text));
  if (one.output_type === "error") return fenced("", printed((one.traceback ?? []).join("\n")) || `${one.ename}: ${one.evalue}`);
  const data = one.data ?? {};
  if (data["text/markdown"]) return joined(data["text/markdown"]);
  // 图旁边也带一句 text/plain（<Figure size 640x480 …>），没用
  if (Object.keys(data).some((mime) => mime.startsWith("image/"))) return null;
  return fenced("", printed(data["text/plain"]));
}

/** 笔记本 → 一段段 Markdown，和里面有没有图。 */
function blocks(book, picture) {
  const lang = book.metadata?.language_info?.name ?? book.metadata?.kernelspec?.language ?? "";
  const found = [];
  let pictures = false;
  const put = (block) => {
    if (block === null) pictures = true;
    found.push(block ?? `*[${picture}]*`);
  };
  for (const cell of book.cells) {
    const source = joined(cell.source);
    if (cell.cell_type === "markdown") {
      // 贴进笔记本的图存在附件里
      put(source.replace(/!\[[^\]]*\]\(attachment:[^)]*\)/g, () => ((pictures = true), `*[${picture}]*`)));
    } else if (cell.cell_type === "code") {
      if (source.trim()) put(`\`In [${cell.execution_count ?? " "}]\`\n\n${fenced(lang, source)}`);
      for (const one of cell.outputs ?? []) put(output(one));
    } else if (source.trim()) {
      put(fenced("", source));
    }
  }
  return { found: found.filter((block) => block.trim()), pictures };
}

/** 截到最多 `limit` 个字节，不截断字。 */
function clipped(text, limit) {
  const bytes = Buffer.from(text);
  if (bytes.length <= limit) return text;
  let end = limit;
  while (end > 0 && (bytes[end] & 0xc0) === 0x80) end -= 1;
  return bytes.subarray(0, end).toString("utf8");
}

async function open({ path, limit, by }) {
  if ((await fs.stat(path)).size > FILE_MAX) throw fail("文件太大", { code: codes.TOO_BIG, en: "The file is too large" });
  let book;
  try {
    book = JSON.parse(await fs.readFile(path, "utf8"));
  } catch {
    throw fail("不是 JSON", { code: codes.BROKEN, en: "Not a JSON file" });
  }
  if (Array.isArray(book?.worksheets)) {
    throw fail("旧格式的笔记本（nbformat 3），请先用 Jupyter 打开并另存", { en: "An old notebook (nbformat 3). Open it in Jupyter and save it again" });
  }
  if (!Array.isArray(book?.cells)) throw fail("不是 Jupyter 笔记本", { code: codes.BROKEN, en: "Not a Jupyter notebook" });

  const { found, pictures } = blocks(book, by.lang === "en" ? "Image" : "图片");
  // 一段段放到放不下为止；一段就放不下的（打印了几兆）截短，围栏补上
  const parts = [];
  let left = limit;
  let cut = false;
  for (const block of found) {
    const size = Buffer.byteLength(block) + 2;
    if (size > left) {
      cut = true;
      if (parts.length === 0) parts.push(`${clipped(block, left)}\n${/^`{3,}/m.exec(block)?.[0] ?? ""}`);
      break;
    }
    parts.push(block);
    left -= size;
  }
  return { format: "markdown", text: parts.join("\n\n"), ...(cut ? { cut } : {}), ...(pictures ? { plain: true } : {}) };
}

serve({ "preview.open": open });
