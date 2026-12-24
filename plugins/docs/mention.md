# `@` 候选

在对话的输入框里打 `@`，后面接几个字，列表里先是 Kuai 自己找的文件，接着是插件给的：提交、分支、工单、同事、文档。选了哪条，`@` 和后面的字就换成它的 `text`。

外挂插件：[`mention-git`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/mention-git)，仓库的提交、分支和标签。

## 清单

```toml
[[mention]]
id = "commit"              # 小写字母、数字、-、_
name = "提交"               # 列表里这一段的标题
name_en = "Commits"
```

一个插件可以有几种，各问各的。

## 代码

```js main.js
const { fail, run, serve } = require("./kuai.js");

serve({
  // 字变了，signal 就触发：run 看着它，马上结束 git
  async "mention.list"({ query, cwd, limit }, { signal }) {
    if (!cwd) return { items: [] };
    const args = ["log", "--no-show-signature", `--max-count=${limit}`, "--fixed-strings", "--regexp-ignore-case", `--grep=${query}`, "--format=%h%x09%s%x09%an, %as"];
    const { code, stdout, stderr } = await run("git", args, { cwd, signal });
    if (code) throw fail(stderr.trim());
    const commits = stdout.split("\n").filter(Boolean).map((line) => line.split("\t"));
    return { items: commits.map(([hash, subject, detail]) => ({ text: `${hash} (${subject})`, label: `${hash} ${subject}`, detail })) };
  },
});
```

## 消息

### `mention.list`

`@` 后面打了字，每变一次问一次。

```json
{"jsonrpc": "2.0", "id": 2, "method": "mention.list", "params": {
  "mention": "commit",
  "query": "登录",
  "cwd": "/home/me/app",
  "session": "t12",
  "limit": 20,
  "by": {"lang": "zh-CN", "client": "desktop"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"items": [
  {"text": "3f9c2ab (修复登录)", "label": "3f9c2ab 修复登录", "detail": "张三, 2026-01-05"},
  {"text": "81d0e77 (登录页改版)"}
]}}
```

- `mention` 是清单里的编号。`query` 不会是空的：只打了 `@` 时 Kuai 先把插件起起来，不问。
- `cwd`、`session`：会话的目录和编号。新建会话时没有 `session`，`cwd` 是选的那个目录；两样都可能没有。
- 最多要 `limit` 条，多的不要。要紧的放前面，Kuai 照给的先后列。

回的每一条：

| | |
|---|---|
| `text` | 换进输入框的，可以有几行，16 KB 以内。AI 程序只看得到它，写到不用再查就明白是哪个 |
| `label` | 列表里写的一行，不写是 `text` 的头一行 |
| `detail` | 右边的小字，可以没有 |

没有对得上的回 `{"items": []}`。

## 时限和出错

- 2 秒，包括把插件起起来的时间。赶不上的这一次不列；之后一分钟里还问它，但不等它，免得拖住别的插件。
- 字变了，上一次的收到 [`cancel`](protocol.md#取消)。要联网的留意它，查过的留一会儿：同一个字会来回打。
- 报的错不提示给用户，记在 kuaid 的日志里，命令行里写出来。
- 打字的时候不能问他（`by` 里没有 `ask`）：要登录的写在[设置](settings.md)里。

```json
{"jsonrpc": "2.0", "id": 3, "method": "mention.list", "params": {"mention": "commit", "query": "x", "cwd": "/home/me", "limit": 20, "by": {"lang": "zh-CN", "client": "desktop"}}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32000, "message": "未找到 git 命令", "data": {"en": "git command not found"}}}
```

## 调试

```sh
kuai plugin call . mention.list '{"mention": "commit", "query": "登录", "cwd": "/home/me/app", "limit": 20}'
kuai plugin dev .
kuai plugin mention 登录 --cwd ~/app      # 列出各种候选、插入的内容，没给出来的写原因
kuai plugin log mention-git -f            # 收到什么、回了什么
```
