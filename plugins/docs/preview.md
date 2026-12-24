# 文件预览

把 Kuai 自己显示不了的文件转成能画的东西：文字、Markdown、表格、网页。插件只管转，画是各端的事。

用在文件页（图片除外）、看改动时的[两版对比](#改动对比)和命令行 `kuai fs preview <路径>`；AI 程序也用这条命令读文件。本来就是文字的（`.ipynb`、`.csv`），文件页在源文件和预览之间切换。

外挂插件：[`notebook`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/notebook)，预览 Jupyter 笔记本；[`sqlite`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/sqlite)，预览 SQLite 数据库，用 Python 写的。随 Kuai 提供的 Word、Excel、PowerPoint、CSV 在 [`office`](../builtin/office)。

## 清单

```toml
[[preview]]
id = "jupyter"
extensions = ["ipynb"]   # 不带点，不分大小写
name = "Jupyter"         # 是什么文件：写在 kuai plugin list、check 里
first = true             # 本来就是文字的，也先给预览看；不写先给源文件。用户切换过的照用户的
```

几个插件都认同一种扩展名时，另装的先（后装的在前），再是随 Kuai 提供的；当目录打开的（[`[[files]]`](files.md)）在预览前面。用户可以指定：`kuai plugin use .ipynb notebook`，改回自动写 `auto`。

## 代码

```js main.js
const fs = require("node:fs/promises");
const { codes, fail, serve } = require("./kuai.js");

const joined = (text) => [text ?? ""].flat().join("");
const fenced = (lang, text) => `\`\`\`${lang}\n${text.trimEnd()}\n\`\`\``;

serve({
  async "preview.open"({ path, limit }) {
    const text = await fs.readFile(path, "utf8");
    let book;
    try {
      book = JSON.parse(text);
    } catch {
      throw fail("不是 JSON", { code: codes.BROKEN, en: "Not a JSON file" });
    }

    const parts = [];
    let [size, cut] = [0, false];
    for (const { cell_type, source, outputs } of book.cells) {
      const code = cell_type === "code";
      const printed = (outputs ?? []).map((one) => joined(one.text ?? one.data?.["text/plain"])).join("");
      const part = [code ? fenced("python", joined(source)) : joined(source), printed && fenced("", printed)].filter(Boolean).join("\n\n");
      // 照字节算，放不下的那一格起不要了
      size += Buffer.byteLength(part) + 2;
      if ((cut = size > limit)) break;
      parts.push(part);
    }
    return { format: "markdown", text: parts.join("\n\n"), cut, plain: true };
  },
});
```

## 消息

### `preview.open`

```json
{"jsonrpc": "2.0", "id": 2, "method": "preview.open", "params": {
  "path": "/home/me/app/sales.ipynb",
  "limit": 2097152,
  "purpose": "view",
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "format": "markdown",
  "text": "# 销量\n按月汇总。\n\n`In [2]`\n\n```python\ndf.groupby('month').sum()\n```\n\n```\n1 320\n2 415\n```\n\n*[图片]*",
  "plain": true
}}
```

- `path`：主机上的完整路径。kuaid 看过，是一个在的文件。
- `limit`：内容最多给这么多字节，超了截掉并回 `cut`。给人看是 2 MB，给 AI 程序读是 256 KB。
- `purpose`：`view` 给人看；`agent` 给 AI 程序读，尽量只给文字。
- `by.lang`：插件自己加的字（「图片」）用哪种语言，`zh-CN` 或 `en`。

回的 `format` 四选一：

| `format` | 内容放在 | |
|---|---|---|
| `text` | `text` | 纯文字 |
| `markdown` | `text` | Markdown |
| `html` | `text` | 一份网页。画在隔离的框里，不运行脚本、不联网，样式和图片要写在里面 |
| `sheets` | `sheets` | 表格 |

表格是一张张表、一行行格子，每格是显示的字：

```json Preview
{
  "format": "sheets",
  "sheets": [
    {"name": "订单", "head": true, "rows": [["名称", "数量"], ["螺丝", "300"]], "more": 3000, "more_cols": 4}
  ],
  "more_sheets": 2
}
```

`head` 是头一行是列名：不算进行数，对比两版时照列名对列。知道是列名的才写（数据库的表），不要猜。

没给全的写明，各端照着告诉用户：

| | |
|---|---|
| `cut` | 内容太多，后面的没给 |
| `more`、`more_cols` | 这张表后面还有几行、右边还有几列没给 |
| `more_sheets` | 后面还有几张表没给 |
| `pages`、`pages_shown` | 一页一页的（演示文稿）：一共几页，给了前几页 |
| `plain` | 只带了文字和表格，图片、样式没带 |

一张表最多留 1000 列、100 万格，多的 kuaid 去掉，算进 `more_cols`、`more`。

## 改动对比

看改动时，同一个文件的两版（工作区和暂存区、暂存区和 HEAD、提交和它的上一个）各转一次，Kuai 自己比，插件不用另外做什么，也不知道有两版：

- 表格比格子。同名的表对同一张；有 `head` 的照列名对列，没有的照内容对；插进、删掉一行一列时，后面的照样对得上。
- 别的比文字，一行一行比。`html` 的另要一次 `purpose` 是 `agent` 的，比那份文字。
- 一版转不了时，另一版照样显示，写明原因。

要对比得准：

- 同一个文件每次转出来要一样：不要写上时间、路径、随机的编号。
- 仓库里的那一版写成临时的文件交给插件，`path` 只有扩展名和原来一样。
- 转好的 Kuai 留几分钟，来回切换不会再问。

## 时限和出错

60 秒。报错时界面上写的：

| 错误码 | 什么时候用 | 界面上 |
|---|---|---|
| `-32009` | 文件坏了，或不是这种格式 | 文件已损坏或格式不符 |
| `-32010` | 太大，不转 | 文件过大，无法预览 |
| `-32011` | 加了密 | 文件已加密，无法预览 |
| 别的 | | 无法预览此文件：`message` |

前三种的 `message` 不显示，写进 kuaid 的日志。回了空的内容，界面上写「文件中没有可显示的文字」。

```json
{"jsonrpc": "2.0", "id": 3, "method": "preview.open", "params": {
  "path": "/home/me/app/broken.ipynb",
  "limit": 2097152,
  "purpose": "view",
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32009, "message": "不是 JSON", "data": {"en": "Not a JSON file"}}}
```

## 调试

```sh
kuai plugin call . preview.open '{"path": "/home/me/app/sales.ipynb", "limit": 2097152, "purpose": "view"}'
kuai plugin dev .
kuai fs preview sales.ipynb           # 给人看的那一份
kuai fs preview sales.ipynb --agent   # 给 AI 程序读的那一份
kuai fs preview sales.ipynb --json    # 插件回的原样
kuai fs preview sales.ipynb --diff    # 工作区和暂存区比；--staged 是暂存区和 HEAD，--commit <提交> 是和上一个提交
kuai plugin log notebook -f
```
