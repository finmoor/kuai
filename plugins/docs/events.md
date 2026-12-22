# 订阅

发生了什么，马上告诉插件：会话等人确认、一轮做完、定时任务完成或未能运行，和别的插件报的事。

用来自己做点什么：记账、点灯、触发下一步。只是要把消息发出去的，写成[通知渠道](notify.md)更合适：去处、要哪几类由用户选。

外挂插件：[`disk-watch`](../extra/disk-watch)，有任务未能运行时马上看一次磁盘，不等下一轮。

## 清单

```toml
[events]
subscribe = ["ask", "task_failed", "backup/failed"]
```

| | |
|---|---|
| `ask` | 会话在等人确认、回答 |
| `done` | 会话里的 AI 程序做完了一轮。做了不到 20 秒的不算 |
| `task_done` | 同上，会话是定时任务开的。只运行普通命令的任务没有 |
| `task_failed` | 定时任务运行不了（终端开不了、工作树建不了） |
| `插件名/编号` | 别的插件的[通知类型](notice.md)。自己报的不能自己订 |

`kuai notify kinds` 列出这台主机上现有的。

## 代码

把发生的事记成一个文件：

```js main.js
const fs = require("node:fs/promises");
const path = require("node:path");
const { dataDir, load, save, serve } = require("./kuai.js");

serve({
  async "events.push"({ events }) {
    // 同一件可能来两次：记着做到第几件
    const done = load("done.json", 0);
    const fresh = events.filter(({ seq }) => seq > done);
    if (fresh.length === 0) return;
    const lines = fresh.map(({ at, title, text }) => `${new Date(at).toISOString()} ${title}：${text ?? ""}\n`);
    await fs.appendFile(path.join(dataDir(), "events.log"), lines.join(""));
    save("done.json", fresh.at(-1).seq);
  },
});
```

## 消息

### `events.push`

一批，照先后。

```json
{"jsonrpc": "2.0", "id": 2, "method": "events.push", "params": {"events": [
  {
    "seq": 41,
    "kind": "ask",
    "at": 1797870190856,
    "host": "dev-server",
    "session": {"id": "t12", "name": "修登录", "program": "claude", "cwd": "/home/me/app"},
    "title": "修登录：等待确认",
    "text": "运行 npm test"
  },
  {
    "seq": 42,
    "kind": "task_failed",
    "at": 1797870243517,
    "host": "dev-server",
    "task": {"id": "task1797871210983", "name": "每日巡检", "run": "r41"},
    "title": "定时任务「每日巡检」未能运行",
    "text": "无法创建工作树：磁盘空间不足"
  }
]}}
{"jsonrpc": "2.0", "id": 2, "result": {}}
```

各项同[通知渠道](notify.md#notifysend)的 `notice`；`title`、`text` 是中文的。

回了 `{}` 才算收到。没回的、报错的 kuaid 攒着，5 分钟后、有新的事时、kuaid 重启后，连同新的照先后再交，所以同一件可能来两次，照 `seq` 认。每个插件最多攒 200 件，再多丢最早的。

插件没起着时，有事 kuaid 会起它，不用写 `resident`。

## 时限和出错

30 秒。做得久的先回 `{}`，回头慢慢做。报错的 `message` 只进日志，不给用户看。

## 调试

```sh
kuai plugin call . events.push '{"events": [{"seq": 1, "kind": "ask", "at": 0, "host": "", "title": "测试"}]}'
kuai plugin dev .
kuai plugin log disk-watch -f
```

装上以后，造一件事最快的办法是让一个任务运行不了，仓库的目录没了就是：

```sh
mkdir gone && kuai task add --name 试一下 --repo gone --command echo --prompt hi && rmdir gone
kuai task run 试一下                  # 来一件 task_failed
kuai task delete 试一下 -y
```
