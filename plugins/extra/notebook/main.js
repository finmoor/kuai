// 预览 Jupyter 笔记本：转成 Markdown。说明照原样，代码、输出各是一段代码块；图片只写一句「图片」。
"use strict";

const fs = require("node:fs/promises");

const { codes, fail, serve } = require("./kuai.js");

/** 比这大的不读：里面多半全是图。 */
const FILE_MAX = 100 * 1024 * 1024;
/** 放不下时一段至少给这么多，再多出来的从后面丢。 */
const EACH = 8 * 1024;

/** 笔记本里的字：一整段，或一行一项。 */
const joined = (text) => (Array.isArray(text) ? text.join("") : String(text ?? ""));

/** 去掉末尾的 `mark`。不用正则：中间有很长一串时它要反复数。 */
function trimmed(text, mark) {
  let end = text.length;
  while (end > 0 && text[end - 1] === mark) end -= 1;
  return text.slice(0, end);
}

/** 终端里打印的：去掉颜色和链接；进度条反复回到行首重写的，只留最后写的。 */
function printed(text) {
  const clean = joined(text).replace(/\u001b(?:\[[0-9;?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\))/g, "");
  const lines = clean.split("\n").map((line) => {
    const shown = trimmed(line, "\r");
    return shown.slice(shown.lastIndexOf("\r") + 1);
  });
  return trimmed(lines.join("\n"), "\n");
}

/** 一段代码块：围栏比里面最长的一串反引号多一个。空的回空的。 */
function fenced(lang, text) {
  const code = trimmed(text, "\n");
  if (!code.trim()) return "";
  let longest = 2;
  for (const run of code.match(/`+/g) ?? []) longest = Math.max(longest, run.length);
  const fence = "`".repeat(longest + 1);
  return `${fence}${lang}\n${code}\n${fence}`;
}

/** 网页里的字。 */
function told(html) {
  const names = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };
  return html
    .replace(/<(style|script)\b[^>]*>[^]*?<\/\1\s*>/gi, "")
    .replace(/<\/(?:p|div|h\d|li|tr|table|pre)>|<br\b[^>]*>/gi, "\n")
    .replace(/<\/t[dh]>/gi, "  ")
    .replace(/<[^>]*>/g, "")
    .replace(/&(?:#(\d{1,7})|#x([0-9a-f]{1,6})|(\w{2,4}));/gi, (whole, ten, hex, name) => {
      if (name) return names[name.toLowerCase()] ?? whole;
      const code = ten ? Number(ten) : parseInt(hex, 16);
      return code <= 0x10ffff ? String.fromCodePoint(code) : whole;
    })
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean)
    .join("\n");
}

/** 笔记本 → 一段段 Markdown，和里面有没有没带出来的（图、样式）。 */
function blocks(book, english) {
  const lang = book.metadata?.language_info?.name ?? book.metadata?.kernelspec?.language ?? "";
  const picture = english ? "*[Image]*" : "*[图片]*";
  const widget = english ? "*[Interactive widget]*" : "*[交互控件]*";
  let plain = false;
  const left = (mark) => ((plain = true), mark);

  /** 写着的 Markdown：贴在里面的图（附件、整张图写在网址里）换成一句。 */
  const written = (text) =>
    joined(text)
      .replace(/!\[[^\]]{0,1000}\]\(\s*<?(?:attachment:|data:)[^)]*\)/gi, () => left(picture))
      .replace(/<img\b[^>]*?\bsrc\s*=\s*["']?(?:attachment:|data:)[^>]*>/gi, () => left(picture));

  /** 一格代码的一份输出。 */
  const output = (one) => {
    if (one.output_type === "stream") return fenced("", printed(one.text));
    if (one.output_type === "error") return fenced("", printed((one.traceback ?? []).join("\n")) || `${one.ename}: ${one.evalue}`);
    const data = one.data ?? {};
    const kinds = Object.keys(data);
    if (data["text/markdown"]) return written(data["text/markdown"]);
    // 图旁边也带一句 text/plain（<Figure size 640x480 …>），没用
    if (kinds.some((kind) => /^image\/|plotly|vega|bokeh/.test(kind))) return left(picture);
    const text = printed(data["text/plain"]);
    // 只说了是个什么东西的（<IPython.core.display.HTML object>），内容在网页里
    if (data["text/html"] && (!text || /^<[\w.]+ object[^>]*>$/.test(text))) return left(fenced("", told(joined(data["text/html"]))));
    if (kinds.some((kind) => kind.includes("widget"))) return left(widget);
    return fenced("", text);
  };

  const found = [];
  for (const cell of book.cells) {
    const source = joined(cell?.source);
    if (cell?.cell_type === "markdown") {
      found.push(written(source));
    } else if (cell?.cell_type === "code") {
      if (source.trim()) found.push(`\`In [${cell.execution_count ?? " "}]\`\n\n${fenced(lang, source)}`);
      for (const one of cell.outputs ?? []) found.push(output(one ?? {}));
    } else {
      found.push(fenced("", source));
    }
  }
  return { found: found.filter((block) => block.trim()), plain };
}

/** 截到最多 `limit` 个字节，不截断字；代码块截在中间的补上围栏。 */
function clipped(block, limit) {
  const bytes = Buffer.from(block);
  if (bytes.length <= limit) return block;
  let end = limit;
  while (end > 0 && (bytes[end] & 0xc0) === 0x80) end -= 1;
  const text = bytes.subarray(0, end).toString("utf8");
  let open = "";
  for (const [, run] of text.matchAll(/^ {0,3}(`{3,}|~{3,})/gm)) {
    if (!open) open = run;
    else if (run.startsWith(open)) open = "";
  }
  return open ? `${text}\n${open}` : text;
}

/** 一段最多给多少字节才都放得下：短的给全，剩下的长的平分。 */
function share(sizes, limit) {
  const sorted = [...sizes].sort((a, b) => a - b);
  let left = limit;
  for (const [at, size] of sorted.entries()) {
    const each = Math.floor(left / (sorted.length - at));
    if (size > each) return each;
    left -= size;
  }
  return Infinity;
}

/** 放进 `limit` 个字节：太长的几段截短，还放不下的从后面丢。 */
function fit(found, limit) {
  /** 段与段之间的空行，和截短时补的围栏。 */
  const around = 16;
  const sizes = found.map((block) => Buffer.byteLength(block) + around);
  const most = Math.max(share(sizes, limit), Math.min(EACH, limit));
  const parts = [];
  let left = limit;
  for (const [at, block] of found.entries()) {
    const size = Math.min(sizes[at], most);
    if (size > left) return { parts, cut: true };
    parts.push(clipped(block, size - around));
    left -= size;
  }
  return { parts, cut: sizes.some((size) => size > most) };
}

const WHY = {
  EACCES: ["没有读取权限", codes.DENIED, "No permission to read it"],
  EPERM: ["没有读取权限", codes.DENIED, "No permission to read it"],
  EBUSY: ["文件正被其他程序占用", codes.BUSY, "Another program is using the file"],
};

async function read(path) {
  try {
    if ((await fs.stat(path)).size > FILE_MAX) throw fail("文件太大", { code: codes.TOO_BIG, en: "The file is too large" });
    return await fs.readFile(path, "utf8");
  } catch (err) {
    const [message, code, en] = WHY[err.code] ?? [];
    throw message ? fail(message, { code, en }) : err;
  }
}

async function open({ path, limit, by }) {
  const text = await read(path);
  let book;
  try {
    // 有的编辑器存的开头带一个 BOM
    book = JSON.parse(text.replace(/^\ufeff/, ""));
  } catch {
    throw fail("不是 JSON", { code: codes.BROKEN, en: "Not a JSON file" });
  }
  if (Array.isArray(book?.worksheets)) {
    throw fail("旧格式的笔记本（nbformat 3），请先用 Jupyter 打开并另存", { en: "An old notebook (nbformat 3). Open it in Jupyter and save it again" });
  }
  if (!Array.isArray(book?.cells)) throw fail("不是 Jupyter 笔记本", { code: codes.BROKEN, en: "Not a Jupyter notebook" });

  const { found, plain } = blocks(book, by.lang === "en");
  const { parts, cut } = fit(found, limit);
  return { format: "markdown", text: parts.join("\n\n"), ...(cut ? { cut } : {}), ...(plain ? { plain } : {}) };
}

module.exports = { open };

if (require.main === module) serve({ "preview.open": open });
