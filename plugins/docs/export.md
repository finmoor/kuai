# 导出

把一段对话写成一个文件：网页、JSON、给工单系统用的格式。Markdown 是 Kuai 自己写的，别的格式由插件做。

用在会话、归档的「导出对话」，对话还没归档、归档了都行。命令行：`kuai session export <会话> --format <插件名>/<编号> -o <文件>`，归档的用 `kuai archive export`。

外挂插件：[`export-html`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/export-html)，写成一个不联网也能看的网页。

## 清单

```toml
[[export]]
id = "html"            # 小写字母、数字、-、_
name = "网页"
name_en = "Web page"   # 界面是英文时用；不写用 name
extension = "html"     # 文件的扩展名：字母、数字，不带点
```

## 代码

```js main.js
const { serve } = require("./kuai.js");

/** 对话里什么都可能有：都当文字写。 */
const plain = (text) => String(text ?? "").replace(/[&<>"']/g, (one) => `&#${one.charCodeAt(0)};`);
const block = (text) => `<pre>${plain(text)}</pre>`;

/** 一种条目怎么写。没列的跳过 */
const kinds = {
  user: ({ text }, zh) => `<h2>${zh ? "你" : "You"}</h2>${block(text)}`,
  assistant: ({ text }) => block(text),
  command: ({ command, output }) => block(`$ ${command}\n${output ?? ""}`),
  edit: ({ files }) => files.map(({ path, added, removed }) => block(`${path} +${added} −${removed}`)).join(""),
};

serve({
  "export.render"({ meta, items, by }) {
    const zh = by.lang !== "en";
    const body = items.map((item) => kinds[item.kind]?.(item, zh) ?? "").join("\n");
    const head = `<meta charset="utf-8">\n<title>${plain(meta.title)}</title>`;
    return { text: `<!doctype html>\n<html lang="${zh ? "zh-CN" : "en"}">\n${head}\n<h1>${plain(meta.title)}</h1>\n${body}\n</html>\n` };
  },
});
```

## 消息

### `export.render`

整段对话一次给，回整个文件的内容。

```json
{"jsonrpc": "2.0", "id": 2, "method": "export.render", "params": {
  "format": "html",
  "meta": {
    "title": "修登录",
    "program": "Claude Code",
    "model": "claude-opus-5-5",
    "cwd": "/home/me/app",
    "host": "dev-server",
    "when": "2026-12-22 10:30"
  },
  "items": [
    {"id": "u1", "turn": 1, "at": 1797870100000, "status": "done", "kind": "user", "text": "登录页报 500，看一下"},
    {"id": "c1", "turn": 1, "at": 1797870104000, "end": 1797870109000, "status": "failed",
     "kind": "command", "command": "npm test", "output": "1 failing\n", "exit": 1},
    {"id": "e1", "turn": 1, "at": 1797870121000, "end": 1797870121000, "status": "done", "kind": "edit", "files": [
      {"path": "src/login.ts", "op": "update", "added": 1, "removed": 1, "hunks": [
        {"old_start": 12, "new_start": 12, "lines": [" const user = find(name);", "-return user.id;", "+return user?.id;"]}
      ]}
    ]},
    {"id": "a1", "turn": 1, "at": 1797870130000, "status": "done", "kind": "assistant", "text": "用户不存在时没有判断，已修好。"},
    {"id": "t1", "turn": 1, "at": 1797870130000, "end": 1797870130000, "status": "done", "kind": "turn", "ms": 30000, "outcome": "done"}
  ],
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"text": "<!doctype html>\n<html lang=\"zh-CN\">…</html>\n"}}
```

- `format` 是 `[[export]]` 的 `id`。
- `meta` 是写在开头的几行：标题、程序的名字、模型、目录、主机、导出的时刻（已写成字）。没有的是空的。
- `items` 照先后，从第一句到最后一句。各种 `kind` 带什么见 [session.md 的「条目」](session.md#条目)，和那里只差一样：一轮结束（`turn`）写的是 `outcome`，`done`、`stopped`（打断了）、`failed`。
- 没见过的 `kind` 跳过，不要报错：以后会加。
- `by.lang` 是导出的人用的语言，「你」「程序」「目录」这些字照它写。

回答里 `text` 是文件的内容；建议的文件名写 `name`，不写时照对话的标题起：

```json
{"jsonrpc": "2.0", "id": 3, "method": "export.render", "params": {
  "format": "csv",
  "meta": {"title": "修登录", "program": "Codex", "model": "", "cwd": "/home/me/app", "host": "dev-server", "when": "2026-12-22 10:31"},
  "items": [{"id": "u1", "turn": 1, "at": 1797870100000, "status": "done", "kind": "user", "text": "登录页报 500，看一下"}],
  "by": {"lang": "en"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"name": "login.csv", "text": "who,text\nyou,登录页报 500，看一下\n"}}
```

图片只给编号和名字，内容取不到。

## 时限和出错

- 60 秒。长对话有几千条，不要一条一条地做慢事。
- 报错时界面上写「导出失败：`message`」。

写成网页的：对话里什么都可能有（一段 `<script>`、一个 `javascript:` 链接），都要当文字转义。

## 调试

```sh
kuai plugin call . export.render - < samples/login.json         # 存着的一段对话：export.render 的参数
kuai plugin dev .
kuai session formats                                          # 看有没有自己的
kuai session export t12 --format export-html/html -o out.html
kuai plugin log export-html -f                                # 整段对话的 items 就在里面，存下来当测试用的数据
```
