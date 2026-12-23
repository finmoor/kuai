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

## 代码

复制 `origin` 上的网页地址，文件的指到现在这次提交：

```js main.js
const path = require("node:path");
const { fail, run, serve } = require("./kuai.js");

serve({
  // 有几条命令的照 command 分
  async "command.run"({ command, target }) {
    const cwd = target.kind === "file" ? path.dirname(target.path) : target.path;
    const git = async (...args) => {
      const { code, stdout, stderr } = await run("git", args, { cwd });
      if (code) throw fail(stderr.trim());
      return stdout.trim();
    };
    const remote = await git("remote", "get-url", "origin");
    const web = remote.replace(/^git@(.+?):/, "https://$1/").replace(/\.git$/, "");
    if (target.kind === "repo") return { copy: web };
    const commit = await git("rev-parse", "HEAD");
    const dir = await git("rev-parse", "--show-prefix");
    return { copy: `${web}/blob/${commit}/${encodeURI(dir + path.basename(target.path))}` };
  },
});
```

## 消息

### `command.run`

用户点了一条。

```json
{"jsonrpc": "2.0", "id": 2, "method": "command.run", "params": {
  "command": "copy",
  "target": {"kind": "file", "path": "/home/me/app/src/main.rs"},
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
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
  "by": {"lang": "zh-CN", "client": "mobile", "ask": "8be27d…"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"url": "https://board.example.com/app"}}
```

`target` 是点的那个：

| | |
|---|---|
| `kind` | `session`、`file`、`repo` |
| `path` | 文件的完整路径，仓库的目录，会话的工作目录 |
| `session`、`name`、`program` | 会话才有：编号、名字、里面的 AI 程序（没有就不带） |

`by` 是谁点的，见[谁发起的](protocol.md#谁发起的)。要他填点什么、确认一下的，做的时候问（[`host.ask`](protocol.md#hostask)）。

回的都可以没有，什么都不用说就回 `{}`：

| | |
|---|---|
| `message` | 提示里的一句 |
| `url` | 点它的那一端打开这个网址。只认 `http://`、`https://`。写 `http://localhost:3000` 这样主机自己的地址，把端口转过去再打开 |
| `copy` | 点它的那一端复制这段字，并提示「已复制」 |
| `insert` | 往会话的输入框里插一段字：`session` 是哪个会话，不写是点的那个，两样都没有的不插、提示里写明。显示着对话的接在草稿后面，显示着终端的插进程序的输入框。不会替用户按回车，控制字符、末尾的换行去掉 |
| `open` | 跳过去看，写一样：`session` 会话的编号，`file` 文件的完整路径，`page` 插件的页面（`插件名/编号`）。不在了的不跳，提示里写明 |
| `errors` | 填的哪几格不对（字段的编号 → 原因）。命令没有表单，用不上 |

```json
{"jsonrpc": "2.0", "id": 4, "method": "command.run", "params": {
  "command": "issue",
  "target": {"kind": "session", "session": "t12", "name": "修登录", "path": "/home/me/app"},
  "by": {"lang": "zh-CN", "client": "web", "ask": "27cc0e…"}
}}
{"jsonrpc": "2.0", "id": 4, "result": {
  "insert": {"text": "按 #42 的描述修复登录失败"},
  "open": {"session": "t12"}
}}
```

命令行只把网址、要复制的、要打开的写出来，自己不打开、不复制；`insert` 插进没有对话的终端，有对话的也写出来。加 `--json` 是结果的原样，网址是主机自己的地址的多一格 `local`。

## 时限和出错

- 60 秒，等用户回答的时间不算。做得久的看着 [`cancel`](protocol.md#取消)，报一报[进度](protocol.md#hostprogress)。
- 做不成就报错，`message` 原样提示给用户，写清原因和怎么办（「当前提交中没有此文件」）。英文的写在 `data.en`。

## 调试

```sh
kuai plugin call . command.run '{"command": "copy", "target": {"kind": "repo", "path": "/home/me/app"}}'   # 不装，直接问它一句
kuai plugin dev .                                   # 直接运行正在写的目录
kuai plugin run permalink/copy --file src/main.rs   # 不用点菜单
kuai plugin run my-plugin/login --repo . --answer code=402713   # 插件中途问的，先答好
kuai plugin log permalink -f                        # 看收发的每一行
```
