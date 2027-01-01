# 背景资料

每个 AI 会话开头加一段：团队规范、值班表、别的系统里查来的。用户不用每次说，也不用写进各个仓库。

一直不变、跟着仓库走的，写进仓库的 `AGENTS.md` 就行。AI 程序要用时才查的，做成 [MCP 服务](mcp.md)。

外挂插件：[`team-kit`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/team-kit)，团队文档目录里的 `rules.md`。

## 清单

```toml
[[context]]
id = "recent"                  # 小写字母、数字、-、_
name = "最近的提交"             # 这一段的标题
name_en = "Recent commits"
```

## 代码

```js main.js
const { run, serve } = require("./kuai.js");

serve({
  async "context.open"({ cwd, dir }, { signal }) {
    if (!dir) return {};       // 不在仓库里的不加
    const { code, stdout } = await run("git", ["log", "-5", "--no-show-signature", "--format=%h %an %s"], { cwd, signal });
    return { text: code ? "" : stdout };
  },
});
```

## 消息

### `context.open`

会话要开始了。

```json
{"jsonrpc": "2.0", "id": 2, "method": "context.open", "params": {
  "context": "recent",
  "cwd": "/home/me/app",
  "project": "app",
  "dir": "/home/me/app",
  "program": "claude",
  "how": "start",
  "limit": 1000,
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"text": "3f9c2ab 张三 修复登录\n"}}
```

| | |
|---|---|
| `cwd` | 会话的目录 |
| `project`、`dir` | 项目的名称，和主仓库的目录（`cwd` 可能是它的一个工作树）。不在仓库里的没有 |
| `program` | 哪家程序：`claude`、`codex`、`opencode`、`agy`、`pi` |
| `how` | `start` 新开。`clear`、`compact` 是清空、压缩以后再给一遍，只有 Claude Code 有 |
| `limit` | 最多多少 token |

没有要说的回 `{}` 或空的 `text`。

- Claude Code 开会话时就看到了。别家要自己来取：Kuai 给它们一个工具，说明里写着开始工作前先看一遍，多数会照做，不保证。
- 继续以前的对话不再给，里面已经有了。
- AI 程序看到的写明是哪个插件给的资料，不是用户说的话：写事实和约定，不写命令。
- 不要放密码、令牌：它会发给模型，也留在对话的记录里。

## 时限和出错

- 一共等 2 秒，包括把插件起起来的时间，几个插件一起问。赶不上的这次不带：要联网的先存一份，答旧的，回头再更新。
- 一份最多 1000 token，各个插件合计最多 2000，超过的整份不带。
- 没带上的，AI 程序看得到是哪一份；原因在 `kuai plugin context` 和 kuaid 的日志里。会话照常开始。

## 调试

```sh
kuai plugin call . context.open '{"context": "recent", "cwd": "/home/me/app", "dir": "/home/me/app", "program": "claude", "how": "start", "limit": 1000}'
kuai plugin dev .
kuai plugin context --cwd ~/app          # 各个插件给的合起来的样子，没带上的写原因
```
