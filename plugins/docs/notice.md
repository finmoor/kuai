# 通知类型

插件自己盯着什么，出了事报给 Kuai：磁盘将满、证书到期、队列堆积。用户在通知渠道里把它和内置的几类（等待确认、定时任务未能运行……）一起勾，发到哪由[通知渠道](notify.md)管。

外挂插件：[`disk-watch`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/disk-watch)，磁盘用到九成时报一次。

## 清单

```toml
resident = true              # 一直跑着。要自己盯着什么的才写。写在清单最上面，各个 [[…]] 之前

[[notice]]
id = "low"                   # 小写字母、数字、-、_。别处写成「插件名/编号」：disk-watch/low
name = "磁盘将满"
name_en = "Disk almost full"
default = true               # 新加的通知渠道默认勾上。只给要人去处理的写
```

`resident`：插件平时用到才起，没人用 10 分钟后结束。写了它就一直跑着：

- kuaid 启动、插件启用后 10 秒内起它，不因为没人用而结束。
- 自己退出了，10 秒内再起；起不来的过 5 分钟再试。
- 启用时会告诉用户它一直在后台运行。

只是等着被叫的（订阅、渠道、触发器）不用写：有事时 kuaid 会起它。

## 代码

```js main.js
const fs = require("node:fs/promises");
const os = require("node:os");
const { load, notice, save, serve } = require("./kuai.js");

/** 满了报一次，记下；降下来了再重新算。 */
async function check() {
  const { bavail, blocks } = await fs.statfs(os.homedir());
  const used = Math.round((1 - bavail / blocks) * 100);
  const told = load("told.json", false);
  if (used >= 90 && !told) {
    // 没人收的是 false，不算报过
    save("told.json", await notice({ kind: "low", title: `磁盘已用 ${used}%`, title_en: `Disk is ${used}% full` }));
  }
  if (used < 88 && told) save("told.json", false);
}

serve({}, {
  start() {
    // 握手以后才能问 kuaid，所以隔一会儿再看第一次
    setInterval(() => check().catch(console.error), 60_000);
  },
});
```

## 消息

### `host.notice`

插件发，报一件事。

```json
{"jsonrpc": "2.0", "id": 1, "method": "host.notice", "params": {
  "kind": "low",
  "title": "/ 已用 93%",
  "text": "剩余 6.8 GB",
  "title_en": "/ is 93% full",
  "text_en": "6.8 GB left"
}}
{"jsonrpc": "2.0", "id": 1, "result": {"heard": true}}
```

- `kind` 是 `[[notice]]` 的 `id`。
- `title`、`text` 是给人看的两行，`text` 可以不写。`title_en`、`text_en` 是英文的，去处选了英文时用；不写就用前两样。
- `title` 最多 200 个字、`text` 最多 4000 个，多的去掉。
- `heard`：有没有人收，就是有没有渠道勾了这一类、有没有插件订阅它。`true` 只说明 kuaid 收下了，发送失败的由它重试。
- 同一件事不要反复报：报过的记在数据目录里，好转了再重新算（`disk-watch` 要降到通知的线以下 2 个百分点，再满才再报）。`heard` 是 `false` 的不要记：装插件往往在添加渠道之前，记了就再也不报了。

SDK 里 `notice()` 直接回 `heard`。

## 时限和出错

kuaid 一秒左右就有回答。

| 错误码 | |
|---|---|
| `-32602` | `kind` 没在清单里声明，或没写 `title` |
| `-32006` | 同一类两秒内报了两次，这一次没收 |

```json
{"jsonrpc": "2.0", "id": 2, "method": "host.notice", "params": {"kind": "full", "title": "/ 已用 99%"}}
{"jsonrpc": "2.0", "id": 2, "error": {"code": -32602, "message": "清单的 [[notice]] 里没有这一类：full"}}
```

## 调试

```sh
kuai plugin call . --wait 2m   # 不装，起来看两分钟：报了什么写出来
kuai plugin dev .
kuai notify kinds              # 现有的类型，看有没有自己的
kuai plugin log disk-watch -f  # 起来了没有、报了什么、收没收、退出的原因
```

等不到条件出现时，把条件调低来试：`kuai plugin config disk-watch percent=1`。
