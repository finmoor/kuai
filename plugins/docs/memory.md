# 项目记忆

读写 Kuai 的项目记忆：同一个项目里，各家 AI 程序的会话共用的那一份。只看得到用户开了记忆的项目。

外挂插件：[`remember`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/remember)，把对话中的一条消息记到项目记忆。

想让会话里的 AI 程序多用几个工具，见 [MCP 服务](mcp.md)。

## 清单

```toml
[grant]
memory = "write"     # read 只读，write 可读写。不写的问不了

[[command]]
id = "keep"
name = "记到项目记忆"
name_en = "Save to project memory"
where = ["message"]
```

启用前会写明「可读取、添加和归档已开启的项目记忆」。

## 代码

```js main.js
const { codes, fail, memory, serve } = require("./kuai.js");

serve({
  async "command.run"({ target }) {
    const about = target.text.split("\n")[0].slice(0, 120);
    try {
      await memory.save(target.path, { name: "release-steps", about, kind: "project", text: target.text });
    } catch (err) {
      if (err.code !== codes.STALE) throw err;
      // 已经有了：读出来，接在后面，带着它的 rev 再存
      const old = await memory.read(target.path, "release-steps");
      await memory.save(target.path, { ...old, text: `${old.text}\n\n${target.text}` });
    }
    return { message: "已保存" };
  },
});
```

## 消息

都是插件问 kuaid。`dir` 是项目里的一个目录，子目录、工作树都算同一个项目。

### `host.memory.projects`

正在使用记忆的项目。

```json
{"jsonrpc": "2.0", "id": 1, "method": "host.memory.projects", "params": {}}
{"jsonrpc": "2.0", "id": 1, "result": {"projects": [{"name": "app", "dir": "/home/me/app", "count": 12}]}}
```

### `host.memory.search`

按词找，不带正文。`query` 空着是全部没归档的；有词的时候归档了的也找，标着 `archived`。

```json
{"jsonrpc": "2.0", "id": 2, "method": "host.memory.search", "params": {"dir": "/home/me/app", "query": "发版"}}
{"jsonrpc": "2.0", "id": 2, "result": {"notes": [
  {"name": "release-steps", "about": "发版前先跑 Linux 测试", "kind": "feedback", "by": "claude", "at": 1798680572, "quote": "发版前先在 Linux 上跑一遍", "rev": "8fd3970a7af9"}
]}}
```

### `host.memory.read`、`host.memory.save`

```json
{"jsonrpc": "2.0", "id": 3, "method": "host.memory.read", "params": {"dir": "/home/me/app", "name": "release-steps"}}
{"jsonrpc": "2.0", "id": 3, "result": {"name": "release-steps", "about": "发版前先跑 Linux 测试", "kind": "feedback", "by": "claude", "at": 1798680572, "quote": "发版前先在 Linux 上跑一遍", "text": "每次发版前先在 Linux 上跑一遍测试。", "rev": "8fd3970a7af9"}}
{"jsonrpc": "2.0", "id": 4, "method": "host.memory.save", "params": {
  "dir": "/home/me/app", "name": "release-steps", "about": "发版前先跑 Linux 测试", "kind": "feedback",
  "quote": "发版前先在 Linux 上跑一遍", "text": "每次发版前先在 Linux 上跑一遍测试，再打标签。", "rev": "8fd3970a7af9"
}}
{"jsonrpc": "2.0", "id": 4, "result": {"name": "release-steps", "about": "发版前先跑 Linux 测试", "kind": "feedback", "by": "remember", "at": 1798690000, "quote": "发版前先在 Linux 上跑一遍", "text": "每次发版前先在 Linux 上跑一遍测试，再打标签。", "rev": "1c02d7be55aa"}}
```

- `name`：a-z、0-9 和 `-`，最多 64 个字。`about` 一行，最多 120 个字；`text` 最多 16 KB，原来就超过的不限。
- `kind`：`feedback` 用户对做法的要求，`user` 用户本人的情况，`project` 项目的情况，`reference` 资料在哪。前两种要有 `quote`，用户的原话。
- 改已有的一条，`rev` 写读到的那个；新加的不写。
- 存下的写明是哪个插件，会话里的 AI 程序和「设置 › 记忆」都看得到。

### `host.memory.archive`

归档：不再列给 AI 程序，用户可以恢复。

```json
{"jsonrpc": "2.0", "id": 5, "method": "host.memory.archive", "params": {"dir": "/home/me/app", "name": "release-steps", "rev": "1c02d7be55aa"}}
{"jsonrpc": "2.0", "id": 5, "result": {}}
```

## 时限和出错

| | |
|---|---|
| `-32013` | 清单没写 `[grant] memory`，或者只写了 `read` 却要写 |
| `-32012` | 这个项目没有使用记忆，或者没有这一条 |
| `-32005` | 已经有这一条，和 `rev` 不一致：重新读，合并了再存 |
| `-32602` | 名称、长度不对，缺原话，或者内容像密钥 |
| `-32015` | 这个项目的记忆满了 |

## 调试

```sh
kuai memory on
kuai plugin dev .
kuai plugin run my-plugin/keep --session t12 --message msg_01
kuai memory list
```
