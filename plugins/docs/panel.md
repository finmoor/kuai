# 面板

往会话的详情里加一节：改动统计、关联的工单。排在 Git 信息后面，可以收起；手机上在会话的菜单里。

内容和[页面](page.md)一样，三种之一：几块、一个网页、一个终端。详情只有 280 像素宽：用 `pairs`、`list`、两三列的表格，不画左栏（`side`）。

命令行：`kuai plugin view <插件名>/<编号> --session <会话>`。

外挂插件：[`session-stats`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/session-stats)，会话所在的仓库里尚未推送的改动，按目录统计。

## 清单

```toml
[[panel]]
id = "stats"
name = "改动统计"
name_en = "Change summary"   # 界面是英文时用；不写用 name
where = "session"            # 放在哪。目前只有会话的详情
```

## 代码

`show`、`actions` 的写法同[页面](page.md#代码)：

```js main.js
const { pages, run, serve } = require("./kuai.js");

const panels = pages({
  stats: {
    async show({ target, by }) {
      const none = { blocks: [{ kind: "text", text: by.lang === "en" ? "No changes" : "没有改动" }] };
      if (!target.path) return none;
      const { stdout } = await run("git", ["-c", "core.quotepath=false", "diff", "--numstat", "HEAD"], { cwd: target.path });
      const rows = stdout.split("\n").filter(Boolean).map((line) => line.split("\t"));
      if (rows.length === 0) return none;
      return {
        blocks: [{
          kind: "table",
          columns: [{ name: "文件" }, { name: "新增", align: "right" }, { name: "删除", align: "right" }],
          rows: rows.map(([added, removed, file]) => ({ cells: [file, added, removed] })),
        }],
      };
    },
    every: 10_000,    // 开着的时候隔 10 秒再问一遍
  },
});

serve(panels.methods, { on: panels.on });
```

用 Python 写，对着的会话在 `view.target`：

```toml
run = ["python3", "main.py"]

[[panel]]
id = "place"
name = "目录"
where = "session"
```

```python main.py
import os

import kuai


def show(view):
    path = view.target.get("path", "")
    names = os.listdir(path) if path else []
    return {"blocks": [{"kind": "pairs", "pairs": [["目录", path], ["文件", str(len(names))]]}]}


panels = kuai.pages({"place": {"show": show, "every": 10}})
kuai.serve({**panels.methods}, on=panels.on)
```

## 消息

同页面的五条，见 [page.md](page.md#消息)。`view.open` 里是 `panel` 和对着的会话 `target`：

```json
{"jsonrpc": "2.0", "id": 2, "method": "view.open", "params": {
  "key": "panel-8c21…",
  "panel": "stats",
  "target": {"kind": "session", "session": "t12", "name": "修登录", "program": "claude", "path": "/home/me/app"},
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"blocks": [
  {"kind": "pairs", "pairs": [["改动", "3 个文件 · +20 −4"]]},
  {"kind": "table", "columns": [{"name": "目录"}, {"name": "新增", "align": "right"}, {"name": "删除", "align": "right"}],
   "rows": [{"cells": ["src/web", 18, 4]}, {"cells": ["docs", 2, 0]}]}
]}}
```

- `target` 同[命令](command.md)的：`path` 是会话的工作目录，`program` 是里面的 AI 程序。会话换了目录，重新打开时才知道。
- 是网页的写上 `height`（像素），不写由各端定。

详情开着、这一节没收起才打开；没人看就关了，插件不用一直算。

## 时限和出错

同[页面](page.md#时限和出错)。出错只影响这一节，可以重试；只写原因，前面的「读取失败：」由界面加。

不在 Git 仓库里、没有工单这样的不是出错：回一句 `text`。

## 调试

```sh
kuai plugin call . view.open '{"key": "a", "panel": "stats", "target": {"kind": "session", "path": "/home/me/app"}}'
kuai plugin dev .
kuai plugin view session-stats/stats --session t12
kuai plugin view session-stats/stats --session t12 --watch
```
