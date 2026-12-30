# 页面

往标题栏加一个页面：待办、构建看板、内部系统的网页、`htop`。插件给内容，三端各照自己的样子画；内容是下面三种之一：

- **几块**：文字、表格、表单、按钮、进度，见[块](#块)。照着就能在三端看，不用写界面。
- **一个网页**：插件自己开的，见[给一个网页](protocol.md#给一个网页)。
- **一个终端**：运行一个程序，关了页面它就结束，不进会话列表。

会话详情里的一节是[面板](panel.md)，消息、块都一样。

命令行：`kuai plugin view <插件名>/<编号>` 把内容写成文字，`--select` 选左栏的一项，`--action` 点一个按钮，`--watch` 接着看变化。

外挂插件：[`todo`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/todo)，几块搭的待办列表，有左栏、表单，几台设备上一起变；[`web-page`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/web-page)，把填的网址放进标题栏，经主机打开。

## 清单

```toml
[[page]]
id = "todo"
name = "待办"
name_en = "To-do"          # 界面是英文时用；不写用 name
icon = "icon.svg"
# name_from = "name"       # 名字让用户起：用这个设置里填的，没填用 name。那个设置要是 text
# bar = false              # 不放在标题栏：从快速打开、插件自己的命令（回 open）打开
```

标题栏里先照插件的名字、再照清单里的先后排。

## 代码

用 SDK 的不用自己收发[消息](#消息)里那几条：`pages` 照 `show` 给的算出变了的几样再发。

```toml
[[page]]
id = "build"
name = "构建"
```

```js main.js
const kuai = require("./kuai.js");

const jobs = [{ id: "1", name: "web", state: "正在构建" }];

const board = kuai.pages({
  build: {
    // 现在该是什么样。打开、选了左栏、点了按钮、refresh() 时都来问
    show: (view) => ({
      blocks: [{
        kind: "table",
        columns: [{ name: "项目" }, { name: "状态" }],
        rows: jobs.map((job) => ({ id: job.id, cells: [job.name, job.state], buttons: [{ id: "stop", text: "停止" }] })),
      }],
    }),
    actions: {
      stop: ({ item }) => {
        jobs.find((job) => job.id === item).state = "已停止";
      },
    },
    every: 5000, // 开着的时候隔 5 秒再问一遍；不写不问
  },
});

kuai.serve({ ...board.methods }, { on: board.on });
// 别处变了：board.refresh()
```

Python 的一样，`show`、`actions` 是函数，`every` 是秒；`view` 带着 `view.item`（左栏选的）、`view.target`（面板对着的会话）、`view.by`：

```toml
run = ["python3", "main.py"]

[[page]]
id = "counter"
name = "计数"
```

```python main.py
import kuai

count = 0


def show(view):
    return {"blocks": [{"kind": "text", "text": f"点了 {count} 次"}, {"kind": "buttons", "buttons": [{"id": "add", "text": "点击"}]}]}


def add(what, view):
    global count
    count += 1


board = kuai.pages({"counter": {"show": show, "actions": {"add": add}}})
kuai.serve({**board.methods}, on=board.on)
```

是网页的，`show` 直接回 `webPage(…)`（Python 回 `{"web": web, "close": close}`），关页面时自动关掉。

## 消息

### `view.open`

有人打开了。两台设备各开一个就是两个 `key`，各回各的。

```json
{"jsonrpc": "2.0", "id": 2, "method": "view.open", "params": {
  "key": "page-3f9c…",
  "page": "todo",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "title": "待办",
  "item": "all",
  "side": [
    {"id": "all", "text": "全部", "detail": "3"},
    {"id": "/home/me/app", "text": "app", "detail": "2", "icon": "folder-git-2", "group": "仓库"}
  ],
  "buttons": [{"id": "sync", "text": "同步", "style": "primary"}],
  "blocks": [{"kind": "text", "text": "暂无待办"}]
}}
```

| | |
|---|---|
| `page` | 清单里的编号；是面板的写在 `panel` 里，对着的会话在 `target` 里 |
| `item` | 插件退出又起来、重新打开时，左栏原来选着的那一项 |
| `again` | 插件退出又起来了，照原来的 `key` 重新打开：是 `true` |

回答里都可以没有：

| | |
|---|---|
| `title` | 内容上面的标题，不写就没有 |
| `side` | 左栏，一项的写法见 [`Item`](#左栏和列表)；`item` 是选着哪一项 |
| `buttons` | 标题右边的[按钮](#按钮) |
| `blocks` | [几块](#块) |
| `web` | 一个网页：`{"port", "path", "height"}`，见[给一个网页](protocol.md#给一个网页) |
| `terminal` | 一个终端：`argv` 是程序和参数（照 PATH 找），`env` 是另加的环境变量，`cwd` 不写是主目录 |

给了 `terminal` 的只再认 `title`：

```json
{"jsonrpc": "2.0", "id": 3, "method": "view.open", "params": {"key": "page-51aa…", "page": "top", "by": {"lang": "zh-CN", "client": "web", "ask": "27cc0e…"}}}
{"jsonrpc": "2.0", "id": 3, "result": {"terminal": {"argv": ["htop"], "env": {"TERM": "xterm-256color"}, "cwd": "/home/me"}}}
```

### `view.select`

选了左栏的一项。回换成的内容，写法同 `view.open`，只写变了的几样；`item` 不写就是选的那一项。

```json
{"jsonrpc": "2.0", "id": 4, "method": "view.select", "params": {"key": "page-3f9c…", "item": "/home/me/app"}}
{"jsonrpc": "2.0", "id": 4, "result": {"title": "app", "blocks": [{"kind": "text", "text": "2 项未完成"}]}}
```

### `view.action`

点了按钮、提交了表单。

```json
{"jsonrpc": "2.0", "id": 5, "method": "view.action", "params": {
  "key": "page-3f9c…",
  "action": "add",
  "item": "all",
  "values": {"text": "更新签名证书"},
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 5, "result": {}}
```

- `action` 是按钮的编号；提交的是表单时，是那一块的编号，填的在 `values` 里，已经照字段查过。密码类已填、这次没改的不出现。
- `item`：表格里的按钮是那一行的编号，别的是左栏选着的那一项。
- 回的同[命令](command.md)：提示一句、打开网址、复制一段字、跳到会话。表单里哪一格不对写在 `errors` 里（字段的编号 → 原因），填的字留着：`{"errors": {"text": "已有同名的待办"}}`。
- 内容变了的，先发 `view.changed` 再回答：用户看到做完时，画面已经是新的。
- 要他再填几样、确认一下的问 [`host.ask`](protocol.md#hostask)，久的报[进度](protocol.md#hostprogress)。只要问一句「确定吗」的，写在按钮的 `confirm` 里就行。

### `view.changed`

插件发的通知：内容变了。给了哪样换哪样，各样整份换；没给的不动。

```json
{"jsonrpc": "2.0", "method": "view.changed", "params": {
  "key": "page-3f9c…",
  "blocks": [{"kind": "progress", "text": "同步", "done": 3, "total": 8}]
}}
```

- 换了以后，同一个 `id` 的表单留着没提交的字，同一个 `id` 的 `group` 留着开合：这两种块写上 `id`。
- 想发就发，发得太密的 kuaid 合成几次。
- 网页、终端自己会变，不用发。`web` 换了端口的要发。

### `view.close`

关了，或者那台设备断开了。开着的定时器、网页、连接收掉。没等到 `view.open` 的回答就关了的，回答以后还会再发一次。

```json
{"jsonrpc": "2.0", "method": "view.close", "params": {"key": "page-3f9c…"}}
```

开着页面时插件不算闲着，不会被结束。

## 块

每块写 `kind`，都可以带 `id`。写了这一版不认得的种类的，显示它的 `text`，没有就不画。

```json Block
{"kind": "text", "text": "**3 项**未完成，见 [看板](https://board.example.com)"}
{"kind": "code", "lang": "sh", "text": "npm ci\nnpm test"}
{"kind": "diff", "text": "--- a/x.txt\n+++ b/x.txt\n@@ -1 +1 @@\n-旧\n+新\n"}
{"kind": "image", "path": "/home/me/shot.png", "alt": "首页"}
{"kind": "table", "columns": [{"name": "文件"}, {"name": "行数", "align": "right"}], "rows": [
  {"id": "f1", "cells": ["main.rs", 120], "buttons": [{"id": "open", "text": "打开"}]}
]}
{"kind": "pairs", "pairs": [["分支", "main"], ["提交", "8f3a21c0"]]}
{"kind": "list", "items": [{"text": "发布说明未更新", "detail": "docs/CHANGELOG.md", "status": "error", "path": "/home/me/app/docs/CHANGELOG.md"}]}
{"id": "add", "kind": "form", "submit": "添加", "fields": [{"id": "text", "label": "事项", "required": true}], "values": {"text": ""}}
{"kind": "buttons", "buttons": [{"id": "clear", "text": "清空", "style": "danger", "confirm": {"title": "清空已完成的待办？", "text": "此操作无法撤销。", "button": "清空"}}]}
{"kind": "progress", "text": "正在下载", "done": 3, "total": 8}
{"id": "done", "kind": "group", "title": "已完成", "open": false, "blocks": [{"kind": "text", "text": "12 项"}]}
```

| `kind` | |
|---|---|
| `text` | Markdown |
| `code` | 等宽的一段，`lang` 照它上色，不写不上色 |
| `diff` | 统一格式的对比（`git diff` 写的那种） |
| `image` | `path` 是主机上的完整路径，`alt` 是图里是什么，读不到时显示它 |
| `table` | `columns` 的 `align` 是 `left`（不写就是它）、`center`、`right`；`rows` 一行的 `cells` 和列对应，`buttons` 是这一行的按钮。有按钮的行要有 `id` |
| `pairs` | 名称和值 |
| `list` | `items`，写法见[左栏和列表](#左栏和列表) |
| `form` | `fields` 同[设置](settings.md)的字段，不能写 `source`；`values` 是现在的值，不写用 `default`；密码类只写填没填过（`set` 里放字段的编号），值不会给各端；`submit` 是提交按钮上的字。提交发 `view.action`，`action` 是这一块的 `id` |
| `buttons` | 一排[按钮](#按钮) |
| `progress` | `total` 不写、是 0 的画成一直在转 |
| `group` | 一节，`title` 点了开合，`open` 是一开始展开着，不写就是展开。里面放 `blocks` |

### 按钮

`id`、`text`；`style` 是 `primary`（主要的那个）或 `danger`（会删东西的），不写是普通的；写了 `confirm` 的点了先问一句：`title`、`text`、确定那个按钮上的字 `button`（不写就用 `text`）。

### 左栏和列表

```json Item
{"id": "r250", "text": "2.5.0", "detail": "今天", "status": "busy", "icon": "tag", "group": "进行中", "children": [{"id": "build", "text": "构建"}]}
{"text": "修复安装包签名", "detail": "会话", "session": "t12"}
{"text": "证书", "url": "https://certs.example.com"}
```

- `detail` 是右边的小字；`status` 是 `ok`、`busy`、`warn`、`error` 之一，画成一个点。
- `icon` 是[图标](#图标)的名字。
- `group`：和上一项的不一样时，在它上面写一行小标题。
- `children`：下一层。
- 列表里的可以带 `url`、`path`（主机上的完整路径）、`session`，点了打开。左栏的点了是选它，要有 `id`。

### 图标

写 [Lucide](https://lucide.dev/icons) 的名字，能用下面这些，别的不画：

`activity` `archive` `bell` `book-open` `bookmark` `bot` `bug` `calendar` `chart-column` `check` `circle`
`circle-check` `circle-slash` `circle-x` `clock` `cloud` `code` `container` `cpu` `database` `download` `eye` `file`
`file-archive` `file-code` `file-diff` `file-text` `files` `flag` `flask-conical` `folder` `folder-git-2`
`folder-open` `git-branch` `git-commit-horizontal` `git-merge` `git-pull-request` `globe` `hammer` `hard-drive`
`house` `image` `info` `key-round` `link` `list` `list-todo` `lock` `mail` `map` `message-square` `monitor` `network`
`package` `panel-right` `pin` `play` `plug` `plus` `refresh-cw` `rocket` `search` `server` `settings` `shield`
`square` `star` `tag` `terminal` `trash` `triangle-alert` `unplug` `upload` `user` `users` `wrench` `x` `zap`

## 时限和出错

- `view.open` 30 秒，`view.select` 10 秒，`view.action` 60 秒。回得慢的先给一份「正在读取」，算好了发 `view.changed`。
- 报错的原因原样给用户看：`view.open` 的写在页面里，可以重试；另两个是提示。还没填设置的也这样报：旁边有
  「插件设置…」，填好自动再打开一次。
- 插件退出了，kuaid 马上起它、照原来的 `key` 重新打开，连着三次不成写明原因。页面开着、`refresh` 时出的错只进日志，画面留着上一次的。

给各端以前 kuaid 收拾一遍，不对的在日志里写明（`kuai plugin log`）：

- 一共最多 2 MB、500 块；一张表 1000 行、30 列，一个列表 1000 项，组和下一层最多 5 层。多的截掉，写明只显示前面的。
- 颜色转义、控制字符去掉。
- 图片、`path` 要是主机上有的完整路径，网址只许 `http://`、`https://`，不对的去掉。
- 哪一块写坏了只坏那一块，画成「无法显示此内容」，日志里写明是哪一格、哪里不对。

## 调试

```sh
kuai plugin call . view.open '{"key": "a", "page": "build"}' view.action '{"key": "a", "action": "stop", "item": "1"}'
kuai plugin dev .                                    # 文件改了，开着的页面自己重新打开
kuai plugin view todo/todo                           # 写成文字；按钮后面是给 --action 用的编号
kuai plugin view todo/todo --action add --value text=写文档
kuai plugin view todo/todo --action done --item 3f9c…    # 表格里那一行的
kuai plugin view todo/todo --watch --json            # 每次变化一行
kuai plugin show todo                                # 谁开着
```
