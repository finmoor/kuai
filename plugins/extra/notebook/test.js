// node --test plugins/extra/notebook/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { open } = require("./main.js");

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-notebook-"));
test.after(() => fs.rmSync(dir, { recursive: true }));

const file = (text) => {
  const at = path.join(dir, "a.ipynb");
  fs.writeFileSync(at, text);
  return at;
};
const code = (source, ...outputs) => ({ cell_type: "code", execution_count: 1, source, outputs });
const shown = (data) => ({ output_type: "display_data", data });
const stream = (text) => ({ output_type: "stream", name: "stdout", text });

/** 打开一本，`cells` 是各格。 */
const page = (cells, { limit = 2 << 20, lang = "zh-CN" } = {}) =>
  open({ path: file(JSON.stringify({ nbformat: 4, metadata: { language_info: { name: "python" } }, cells })), limit, purpose: "view", by: { lang } });

/** 只看一份输出写成什么。 */
const one = async (output, lang) => (await page([code("", output)], { lang })).text;

test("说明、代码、输出各是一段；原始格子写成代码块", async () => {
  const got = await page([
    { cell_type: "markdown", source: ["# 销量\n", "按月汇总。"] },
    code(["df.sum()\n"], stream(["1 320\n", "2 415\n"])),
    { cell_type: "raw", source: "照原样" },
    { cell_type: "code", source: "没跑过", outputs: [] },
  ]);
  assert.deepEqual(got, {
    format: "markdown",
    text: "# 销量\n按月汇总。\n\n`In [1]`\n\n```python\ndf.sum()\n```\n\n```\n1 320\n2 415\n```\n\n```\n照原样\n```\n\n`In [ ]`\n\n```python\n没跑过\n```",
  });
});

test("终端里打印的：颜色、链接去掉；进度条只留最后写的，以回到行首收尾的也是", async () => {
  assert.equal(await one(stream("\u001b[1;31m红\u001b[0m \u001b]8;;http://a\u0007链接\u001b]8;;\u0007\n")), "```\n红 链接\n```");
  assert.equal(await one(stream("10%\r50%\r100%\n完成\r\n")), "```\n100%\n完成\n```");
  assert.equal(await one(stream("10%\r100%\r")), "```\n100%\n```");
  assert.equal(await one(stream("\r\n\r\r\n")), "");
});

test("很长的一行、很长的一串换行、很多反引号：都不拖住", async () => {
  const since = Date.now();
  await page([
    code("", stream("x".repeat(3 << 20)), stream(`${"\n".repeat(1 << 20)}尾`)),
    code("", stream("` ".repeat(300_000)), stream("\r".repeat(1 << 20))),
    { cell_type: "markdown", source: "![".repeat(20_000) },
  ]);
  assert.ok(Date.now() - since < 5000, `${Date.now() - since} 毫秒`);
});

test("出错的：写着堆栈就给堆栈，没写的给那一句", async () => {
  assert.equal(await one({ output_type: "error", ename: "ValueError", evalue: "不行", traceback: ["\u001b[31m第 1 行\u001b[0m", "ValueError: 不行"] }), "```\n第 1 行\nValueError: 不行\n```");
  assert.equal(await one({ output_type: "error", ename: "ValueError", evalue: "不行", traceback: [] }), "```\nValueError: 不行\n```");
});

test("图写成一句：输出的、附件、整张写在网址里的", async () => {
  const got = await page([
    code("", shown({ "image/png": "AAAA", "text/plain": "<Figure>" }), shown({ "application/vnd.plotly.v1+json": {}, "text/plain": "Figure()" })),
    { cell_type: "markdown", source: "前 ![图](attachment:a.png) ![](data:image/png;base64,AAAA) <img alt='x' src=\"data:image/png;base64,BBBB\"> 后 ![网上的](https://a/b.png)" },
    code("", shown({ "text/markdown": "**好** ![](data:image/gif;base64,CCCC)" })),
  ]);
  assert.equal(got.text, "*[图片]*\n\n*[图片]*\n\n前 *[图片]* *[图片]* *[图片]* 后 ![网上的](https://a/b.png)\n\n**好** *[图片]*");
  assert.equal(got.plain, true);
  assert.equal(await one(shown({ "image/png": "AAAA" }), "en"), "*[Image]*");
});

test("网页的输出：有写成字的用它，没有的取网页里的字；控件写一句", async () => {
  assert.equal(await one(shown({ "text/html": "<table>…</table>", "text/plain": "   a\n0  1" })), "```\n   a\n0  1\n```");
  const html = "<style>p { color: red }</style><h1>合计</h1><table><tr><td>a</td><td>1 &lt; 2</td></tr></table>尾&#33;&nbsp;&hello;";
  assert.equal(await one(shown({ "text/html": html, "text/plain": "<IPython.core.display.HTML object>" })), "```\n合计\na  1 < 2\n尾! &hello;\n```");
  assert.equal(await one(shown({ "text/html": [html] })), "```\n合计\na  1 < 2\n尾! &hello;\n```");
  assert.equal(await one(shown({ "application/vnd.jupyter.widget-view+json": {}, "text/plain": "HBox(…)" })), "*[交互控件]*");
  assert.equal(await one(shown({ "application/javascript": "alert(1)" })), "");
});

test("放不下：长的几段截短，后面的照给；代码块补上围栏，不截断字", async () => {
  const cells = [{ cell_type: "markdown", source: "开头" }, code("print()", stream("长".repeat(100_000))), { cell_type: "markdown", source: "结尾" }];
  const got = await page(cells, { limit: 40_000 });
  assert.equal(got.cut, true);
  const bytes = Buffer.byteLength(got.text);
  assert.ok(bytes <= 40_000 && bytes > 39_000, `${bytes}`);
  assert.match(got.text, /^开头\n\n`In \[1\]`\n\n```python\nprint\(\)\n```\n\n```\n长+\n```\n\n结尾$/);
  // 自己的代码块写到一半截断的说明也补上
  const long = await page([{ cell_type: "markdown", source: `~~~~js\n\`\`\`\n${"a".repeat(50_000)}\n~~~~` }, { cell_type: "markdown", source: "结尾" }], { limit: 20_000 });
  assert.match(long.text, /^~~~~js\n```\na+\n~~~~\n\n结尾$/);
  // 格子太多：前面的给全，后面的丢
  const many = await page(Array.from({ length: 500 }, (_, at) => ({ cell_type: "markdown", source: `${at} ${"b".repeat(1000)}` })), { limit: 100_000 });
  assert.equal(many.cut, true);
  assert.ok(many.text.startsWith("0 b") && !many.text.includes("499 b") && Buffer.byteLength(many.text) > 95_000);
  // 正好放得下的不截
  assert.equal((await page(cells, { limit: 301_000 })).cut, undefined);
});

test("开头带 BOM 的读得进去；不是笔记本、旧格式、读不了的各说各的", async () => {
  const at = file(`\ufeff${JSON.stringify({ cells: [{ cell_type: "markdown", source: "好" }] })}`);
  const ask = { path: at, limit: 1000, purpose: "agent", by: { lang: "zh-CN" } };
  assert.equal((await open(ask)).text, "好");
  const why = async (text) => {
    if (text !== undefined) file(text);
    return open(ask).then(() => null, (err) => [err.message, err.code]);
  };
  assert.deepEqual(await why("不是"), ["不是 JSON", -32009]);
  assert.deepEqual(await why("null"), ["不是 Jupyter 笔记本", -32009]);
  assert.match((await why('{"worksheets": []}'))[0], /^旧格式/);
  // 怪的格子不当出错
  file(JSON.stringify({ cells: [null, {}, { cell_type: "code", source: null, outputs: [{ output_type: "display_data" }, {}] }] }));
  assert.equal((await open(ask)).text, "");
  if (process.platform !== "win32" && process.getuid() !== 0) {
    fs.chmodSync(at, 0);
    assert.deepEqual(await why(), ["没有读取权限", -32013]);
    fs.chmodSync(at, 0o600);
  }
});
