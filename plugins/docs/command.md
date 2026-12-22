# 命令

往会话、文件、仓库的菜单里加一条，点了由插件去做：提示一句话、打开一个网址、复制一段字。

三端的菜单最下面一组是插件的命令。命令行：`kuai plugin commands` 列出来，`kuai plugin run <插件名>/<命令>` 运行一条，后面写 `--session <会话>`、`--file <路径>` 或 `--repo <路径>`。

外挂插件：[`permalink`](../extra/permalink)，文件、仓库菜单里「复制网页链接」。`kuai plugin new` 生成的也是一条命令。

## 清单

```toml
[[command]]
id = "copy"                # 这个插件里唯一
name = "复制网页链接"
name_en = "Copy web link"  # 界面是英文时用；不写用 name
where = ["file", "repo"]   # 放在哪种菜单里：session、file、repo，至少写一个
```

## 消息

### `command.run`

用户点了一条。

```json
{"jsonrpc": "2.0", "id": 2, "method": "command.run", "params": {
  "command": "copy",
  "target": {"kind": "file", "path": "/home/me/app/src/main.rs"},
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "message": "当前提交尚未推送，推送后才能打开此链接",
  "copy": "https://github.com/acme/app/blob/a36433b6073e459ba19135c5f11ffd98777d9ea0/src/main.rs"
}}
```

点的是会话：

```json
{"jsonrpc": "2.0", "id": 3, "method": "command.run", "params": {
  "command": "open-board",
  "target": {"kind": "session", "session": "t12", "name": "修登录", "program": "claude", "path": "/home/me/app"},
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"url": "https://board.example.com/app"}}
```

`target` 是点的那个：

| | |
|---|---|
| `kind` | `session`、`file`、`repo` |
| `path` | 文件的完整路径，仓库的目录，会话的工作目录 |
| `session`、`name`、`program` | 会话才有：编号、名字、里面的 AI 程序（没有就不带） |

`by.lang` 是点它的人用的语言，`zh-CN` 或 `en`：写给人看的字照它写。

回的三样都可以没有，什么都不用说就回 `{}`：

| | |
|---|---|
| `message` | 提示里的一句 |
| `url` | 点它的那一端打开这个网址。只认 `http://`、`https://` |
| `copy` | 点它的那一端复制这段字，并提示「已复制」 |

命令行只把这三样写出来，不打开、不复制。

## 时限和出错

- 60 秒。做得久的看着 [`cancel`](protocol.md#取消)。
- 做不成就报错，`message` 原样提示给用户，写清原因和怎么办（「当前提交中没有此文件」）。英文的写在 `data.en`。

## 调试

```sh
kuai plugin dev .                                   # 直接运行正在写的目录
kuai plugin run permalink/copy --file src/main.rs   # 不用点菜单
kuai plugin log permalink -f                        # 看收发的每一行
```
