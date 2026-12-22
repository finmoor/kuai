// Markdown → HTML。认 AI 回复里常见的写法：标题、段落、列表、待办、引用、表格、代码、粗体、斜体、删除线、
// 链接。正文里的 HTML 不当真，一律转义；链接只认 http、https、mailto。
"use strict";

/** 转义：放进标签之间、属性里都行。 */
const escape = (text) => String(text).replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);

const FENCE = /^( {0,3})(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}> ?/;
const ITEM = /^( *)([-*+]|\d{1,9}[.)])(?:( +)(.*))?$/;
/** 段落下面一行 === 或 ---：那一段是标题 */
const UNDER = /^ {0,3}(=+|-{2,})[ \t]*$/;
/** 表格第二行 */
const COLUMNS = /^ {0,3}\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)*\|?[ \t]*$/;

const indent = (line) => line.length - line.trimStart().length;

/** 段落里遇到它就另起一块。编号不从 1 起的不算列表：多半是折下来的「2024. 」 */
function starts(line) {
  const item = ITEM.exec(line);
  return FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || (item !== null && Boolean(item[4]) && !/^(?!1[.)])\d/.test(item[2]));
}

/** 表格的一行拆成格子。 */
const cells = (line) =>
  line
    .trim()
    .replace(/^\|/, "")
    .replace(/(?<!\\)\|$/, "")
    .split(/(?<!\\)\|/)
    .map((cell) => cell.trim().replace(/\\\|/g, "|"));

const isTable = (lines, at) =>
  lines[at].includes("|") && at + 1 < lines.length && COLUMNS.test(lines[at + 1]) && cells(lines[at]).length === cells(lines[at + 1]).length;

function table(lines, at) {
  const aligns = cells(lines[at + 1]).map((mark) => (mark.endsWith(":") ? (mark.startsWith(":") ? "center" : "right") : ""));
  const row = (line, tag) => {
    const found = cells(line);
    return `<tr>${aligns.map((align, i) => `<${tag}${align ? ` class="${align}"` : ""}>${inline(found[i] ?? "")}</${tag}>`).join("")}</tr>`;
  };
  const head = row(lines[at], "th");
  const body = [];
  for (at += 2; at < lines.length && lines[at].trim() && !starts(lines[at]); at += 1) body.push(row(lines[at], "td"));
  return [`<div class="table"><table><thead>${head}</thead><tbody>${body.join("")}</tbody></table></div>`, at];
}

/** 从 `at` 起的一个列表。 */
function list(lines, at) {
  const [, { length: base }, mark] = ITEM.exec(lines[at]);
  const ordered = /\d/.test(mark);
  const items = [];
  let loose = false;
  for (;;) {
    const [, { length: from }, sign, space = " ", first = ""] = ITEM.exec(lines[at]);
    const width = from + sign.length + (space.length > 4 ? 1 : space.length);
    const body = [first];
    let gap = false;
    for (at += 1; at < lines.length; at += 1) {
      const line = lines[at];
      if (!line.trim()) {
        gap = true;
        body.push("");
        continue;
      }
      // 缩进不够、但看得出是下一层的（「1. 」下面只缩进两格）也算它的
      const inside = indent(line) >= width || (ITEM.test(line) && indent(line) >= from + 2);
      if (inside) {
        loose ||= gap;
        body.push(line.slice(Math.min(width, indent(line))));
      } else if (!gap && !starts(line) && !ITEM.test(line)) {
        body.push(line.trimStart());
      } else break;
      gap = false;
    }
    while (body.length > 1 && !body.at(-1)) body.pop();
    items.push(body);
    const next = at < lines.length && !RULE.test(lines[at]) ? ITEM.exec(lines[at]) : null;
    if (!next || next[1].length < base || /\d/.test(next[2]) !== ordered) break;
    loose ||= gap;
  }
  const shown = items.map((body) => {
    body[0] = body[0].replace(/^\[([ xX])\][ \t]+/, (_, done) => (done === " " ? "☐ " : "☑ "));
    return `<li>${blocks(body, !loose)}</li>`;
  });
  const first = Number.parseInt(mark, 10);
  const tag = ordered ? "ol" : "ul";
  return [`<${tag}${ordered && first !== 1 ? ` start="${first}"` : ""}>${shown.join("")}</${tag}>`, at];
}

/** 一段代码。 */
const code = (text, lang = "") => `<pre${lang ? ` data-lang="${escape(lang)}"` : ""}><code>${escape(text)}</code></pre>`;

/** 一行行读成一块块。`tight`：列表项之间没有空行，里面的段落不另起。 */
function blocks(lines, tight = false) {
  const out = [];
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) {
      at += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const [, { length: from }, marks, lang] = fence;
      const end = new RegExp(`^ {0,3}${marks[0]}{${marks.length},}[ \\t]*$`);
      const body = [];
      for (at += 1; at < lines.length && !end.test(lines[at]); at += 1) body.push(lines[at].slice(Math.min(from, indent(lines[at]))));
      at += 1;
      out.push(code(body.join("\n"), lang));
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      // 页面的标题是 h1，正文里的往下排
      const level = Math.min(6, heading[1].length + 2);
      out.push(`<h${level}>${inline(heading[2] ?? "")}</h${level}>`);
      at += 1;
      continue;
    }
    if (RULE.test(line)) {
      out.push("<hr>");
      at += 1;
      continue;
    }
    if (QUOTE.test(line)) {
      const body = [];
      while (at < lines.length && lines[at].trim() && (QUOTE.test(lines[at]) || !starts(lines[at]))) {
        body.push(lines[at].replace(QUOTE, ""));
        at += 1;
      }
      out.push(`<blockquote>${blocks(body)}</blockquote>`);
      continue;
    }
    if (ITEM.test(line)) {
      const [html, next] = list(lines, at);
      out.push(html);
      at = next;
      continue;
    }
    if (isTable(lines, at)) {
      const [html, next] = table(lines, at);
      out.push(html);
      at = next;
      continue;
    }
    const body = [line.trimStart()];
    let under = null;
    for (at += 1; at < lines.length && lines[at].trim() && !under; at += 1) {
      under = UNDER.exec(lines[at]);
      if (under) continue;
      if (starts(lines[at]) || isTable(lines, at)) break;
      body.push(lines[at].trimStart());
    }
    const text = inline(body.join("\n").trimEnd());
    if (under) {
      const level = under[1][0] === "=" ? 3 : 4;
      out.push(`<h${level}>${text}</h${level}>`);
    } else out.push(tight ? text : `<p>${text}</p>`);
  }
  return out.join("\n");
}

const INLINE = new RegExp(
  [
    /(?<ticks>`+)(?<code>[^`](?:[^]*?[^`])?)\k<ticks>(?!`)/,
    /\\(?<literal>[!-/:-@[-`{-~])/,
    /!?\[(?<label>(?:\\.|[^\\[\]]|\[[^[\]]*\])*)\]\((?<href>(?:[^()\s]|\([^()\s]*\))+)(?:\s+"[^"]*")?\)/,
    /<(?<auto>https?:\/\/[^\s<>]+)>/,
    /(?<bare>https?:\/\/[^\s<>"'`\u3000-\u303f\uff00-\uffef]*[^\s<>"'`\u3000-\u303f\uff00-\uffef.,;:!?*_~])/,
    /\*\*(?<strong>\S(?:[^]*?\S)?)\*\*(?!\*)/,
    /(?<![\w_])__(?<strong2>\S(?:[^]*?\S)?)__(?![\w_])/,
    /~~(?<gone>\S(?:[^]*?\S)?)~~/,
    /(?<!\*)\*(?<em>[^\s*](?:[^*]*[^\s*])?)\*(?!\*)/,
    /(?<![\w_])_(?<em2>[^\s_](?:[^_]*[^\s_])?)_(?![\w_])/,
  ]
    .map((one) => one.source)
    .join("|"),
  "g",
);

const link = (href, html) => `<a href="${escape(href)}" rel="noreferrer">${html}</a>`;

/** 没有记号的一段字：行尾两个空格、反斜杠是换行。 */
const plain = (text) => escape(text).replace(/(?: {2,}|\\)\n/g, "<br>\n");

/** 一行里的写法。`linked`：在链接的字里，不再认网址。 */
function inline(text, linked = false) {
  let out = "";
  let last = 0;
  for (const found of text.matchAll(INLINE)) {
    const { code, literal, label, href, auto, bare, strong, strong2, gone, em, em2 } = found.groups;
    out += plain(text.slice(last, found.index));
    last = found.index + found[0].length;
    if (code !== undefined) {
      const shown = /^ .*[^ ].* $/s.test(code) ? code.slice(1, -1) : code;
      out += `<code>${escape(shown.replace(/\n/g, " "))}</code>`;
    } else if (literal !== undefined) {
      out += escape(literal);
    } else if (href !== undefined) {
      const shown = inline(label, true) || escape(href);
      // 指到文件的（src/main.rs:12）没处可去：只留字，停在上面看得到指哪
      out += linked ? shown : /^(https?:|mailto:)/i.test(href) ? link(href, shown) : `<span title="${escape(href)}">${shown}</span>`;
    } else if (auto ?? bare) {
      let url = auto ?? bare;
      // 「（见 https://…）」外面那个括号不是网址的
      while (bare && url.endsWith(")") && url.split(")").length > url.split("(").length) url = url.slice(0, -1);
      if (bare) last -= bare.length - url.length;
      out += linked ? escape(url) : link(url, escape(url));
    } else if (strong ?? strong2) out += `<strong>${inline(strong ?? strong2, linked)}</strong>`;
    else if (gone) out += `<del>${inline(gone, linked)}</del>`;
    else out += `<em>${inline(em ?? em2, linked)}</em>`;
  }
  return out + plain(text.slice(last));
}

/** 一段 Markdown → HTML。 */
const markdown = (text) => blocks(text.replace(/\r\n?/g, "\n").split("\n").map((line) => line.replace(/^[ \t]+/, (space) => space.replace(/\t/g, "    "))));

module.exports = { code, escape, markdown };
