// node --test plugins/extra/export-html/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { markdown } = require("./markdown.js");
const { page } = require("./page.js");

const same = (text, html) => assert.equal(markdown(text).replace(/\n/g, ""), html.replace(/\n/g, ""));

test("Markdown：标题、段落、行内的写法", () => {
  same("# 标题 `a < b`\n正文", "<h3>标题 <code>a &#60; b</code></h3><p>正文</p>");
  same("**粗 *斜* 体**，~~删~~、snake_case_name、\\*原样\\*", "<p><strong>粗 <em>斜</em> 体</strong>，<del>删</del>、snake_case_name、*原样*</p>");
  same("一行  \n换行\n接着", "<p>一行<br>换行接着</p>");
  same("`` a`b ``", "<p><code>a`b</code></p>");
  same("Title\n===\n\n---", "<h3>Title</h3><hr>");
});

test("Markdown：列表套列表、待办、引用、代码、表格", () => {
  same("1. 一\n2. 二\n  - [x] 做完\n  - [ ] 没做\n\n后面", "<ol><li>一</li><li>二<ul><li>☑ 做完</li><li>☐ 没做</li></ul></li></ol><p>后面</p>");
  same("- a\n\n  第二段\n- b", "<ul><li><p>a</p><p>第二段</p></li><li><p>b</p></li></ul>");
  same("3. x\n4. y", '<ol start="3"><li>x</li><li>y</li></ol>');
  same("> 引用\n接着", "<blockquote><p>引用接着</p></blockquote>");
  same("1. 看：\n   ```sh\n   ls -l\n   ```", '<ol><li>看：<pre data-lang="sh"><code>ls -l</code></pre></li></ol>');
  same(
    "说明：\n| 名 | 数 |\n|---|--:|\n| `a\\|b` | 1 |",
    '<p>说明：</p><div class="table"><table><thead><tr><th>名</th><th class="right">数</th></tr></thead><tbody><tr><td><code>a|b</code></td><td class="right">1</td></tr></tbody></table></div>',
  );
});

test("Markdown：链接只认网址，HTML 一律转义", () => {
  const link = (url, text = url) => `<a href="${url}" rel="noreferrer">${text}</a>`;
  same("见 https://example.com/a，还有（https://example.com/b_(c)）和 (https://example.com/d).", `<p>见 ${link("https://example.com/a")}，还有（${link("https://example.com/b_(c)")}）和 (${link("https://example.com/d")}).</p>`);
  same("[**好**](https://example.com/?a=1&b=2)", `<p>${link("https://example.com/?a=1&#38;b=2", "<strong>好</strong>")}</p>`);
  same("[点我](javascript:alert(1)) [文件](src/main.rs:12)", '<p><span title="javascript:alert(1)">点我</span> <span title="src/main.rs:12">文件</span></p>');
  same('<img src=x onerror="alert(1)">', "<p>&#60;img src=x onerror=&#34;alert(1)&#34;&#62;</p>");
  same("```a\"><script>\n</code><script>\n```", '<pre data-lang="a&#34;&#62;&#60;script&#62;"><code>&#60;/code&#62;&#60;script&#62;</code></pre>');
});

const META = { title: "修 <登录>", program: "Claude Code", model: "opus", cwd: "/home/me/app", host: "build-1", when: "2026-12-22 10:30" };
const EVIL = "</style><script>alert(1)</script>";
const ITEMS = [
  { id: "1", turn: 1, at: Date.UTC(2026, 11, 22, 2, 30), status: "done", kind: "user", text: `修一下登录\n${EVIL}`, images: [{ id: "i", mime: "image/png", name: "屏幕.png" }] },
  { id: "2", turn: 1, at: 0, status: "done", kind: "reasoning", text: "先看 **代码**" },
  { id: "3", turn: 1, at: 0, status: "done", kind: "tool", class: "read", name: "Read", target: "src/login.rs", detail: "1-20", output: EVIL },
  { id: "4", turn: 1, at: 0, status: "failed", kind: "command", command: "cargo test", detail: "跑测试", output: "error: 1 failed\n", exit: 101 },
  { id: "5", turn: 1, at: 0, status: "done", kind: "edit", files: [{ path: "src/login.rs", op: "update", hunks: [{ old_start: 1, new_start: 1, lines: ["-old", "+new", " same"] }], added: 1, removed: 1 }] },
  { id: "6", turn: 1, at: 0, status: "declined", kind: "tool", class: "mcp", name: "db.query", target: "", input: '{"sql":"select 1"}', output: "" },
  { id: "7", turn: 1, at: 0, status: "done", kind: "tool", class: "agent", name: "Agent", target: "查文档", output: "查完了", sub: { total: 1, steps: [{ id: "s", kind: "tool", class: "web", name: "WebSearch", target: "oauth", output: "" }] } },
  { id: "8", turn: 1, at: 0, status: "done", kind: "todo", todos: [{ text: "改代码", state: "done" }, { text: "测", state: "active" }, { text: "交" }] },
  { id: "9", turn: 1, at: 0, status: "done", kind: "assistant", text: "改好了：\n\n- `login()`" },
  { id: "10", turn: 1, at: 0, status: "done", kind: "error", text: "用量到了上限" },
  { id: "11", turn: 1, at: 0, status: "done", kind: "turn", ms: 1000, outcome: "stopped" },
  { id: "12", turn: 1, at: 0, status: "done", kind: "以后加的" },
];

test("网页：各种条目都写上，没有脚本，不引用外面", () => {
  const html = page({ format: "html", meta: META, items: ITEMS, by: { lang: "zh-CN" } });
  assert.match(html, /^<!doctype html>\n<html lang="zh-CN">/);
  assert.match(html, /<title>修 &#60;登录&#62;<\/title>/);
  assert.match(html, /<dt>程序<\/dt><dd>Claude Code · opus<\/dd><dt>目录<\/dt><dd>\/home\/me\/app<\/dd><dt>主机<\/dt><dd>build-1<\/dd>/);
  assert.match(html, /<h2>你<time>2026-12-2\d \d\d:\d0<\/time><\/h2>/);
  assert.match(html, /<div class="said">修一下登录\n&#60;\/style&#62;&#60;script&#62;/);
  assert.match(html, /\[图片 屏幕\.png\]/);
  assert.match(html, /<details><summary>思考<\/summary><div><p>先看 <strong>代码<\/strong><\/p><\/div><\/details>/);
  assert.match(html, /<summary>读取 <code>src\/login\.rs<\/code> <span class="dim">1-20<\/span><\/summary>/);
  assert.match(html, /<code>\$ cargo test<\/code> <span class="dim">跑测试<\/span> <span class="bad">退出码 101<\/span>/);
  assert.match(html, /<details open><summary>修改 <code>src\/login\.rs<\/code> <span class="dim">\+1 −1<\/span><\/summary><pre class="diff"><span class="del">-old<\/span><span class="add">\+new<\/span><span class="same"> same<\/span><\/pre>/);
  assert.match(html, /<summary>db\.query <span class="bad">已拒绝<\/span><\/summary><pre><code>\{&#34;sql/);
  assert.match(html, /<summary>子任务 <code>查文档<\/code><\/summary><div class="steps"><div>搜索网页 <code>oauth<\/code><\/div><\/div><pre>/);
  assert.match(html, /☑ 改代码<\/li><li>▸ 测<\/li><li>☐ 交/);
  assert.match(html, /出错: 用量到了上限/);
  assert.match(html, /已停止/);
  // 一处脚本都没有；外面的东西一样不引用
  assert.doesNotMatch(html, /<script|<link|<img|\ssrc=|url\(|@import|javascript:/i);
  assert.equal(html.match(/<\/style>/g).length, 1);
  // 开的标签都关上了
  for (const tag of ["div", "details", "summary", "pre", "ul", "li", "p", "span", "h2"]) {
    assert.equal(html.split(new RegExp(`<${tag}[ >]`)).length, html.split(`</${tag}>`).length, tag);
  }
});

test("网页：英文的", () => {
  const html = page({ format: "html", meta: { ...META, program: "", model: "" }, items: ITEMS, by: { lang: "en" } });
  assert.match(html, /<html lang="en">/);
  assert.match(html, /<h2>You/);
  assert.match(html, /<h2>Reply<\/h2>/);
  assert.match(html, /Exit code 101/);
  // 页面自己的字里没有中文：剩下的都是对话里的
  const words = html.replace(/修.*|屏幕\.png|先看|代码|跑测试|查文档|查完了|改|测|交|好了：|用量到了上限/g, "");
  assert.doesNotMatch(words, /[\u4e00-\u9fff]/);
});
