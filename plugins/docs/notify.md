# 通知渠道

把发生的事发到外面：一个应用、一个群、一个地址。会话等人确认、一轮做完、定时任务完成或未能运行、别的插件报的事（[通知类型](notice.md)）都从这里出去，没有客户端连着时照发。

用户在「管理此主机」的「通知」里加一个去处：选渠道、填要填的、勾要哪几类。命令行：`kuai notify add`。

外挂插件：[`ntfy`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/ntfy)，发到 ntfy 的服务器。随 Kuai 提供的 Webhook、Telegram 在 [`notify`](../builtin/notify)。

## 清单

```toml
[[notify]]
id = "ntfy"            # 这个插件里唯一
name = "ntfy"
name_en = "ntfy"       # 界面是英文时用；不写用 name

[[notify.field]]       # 每个去处要填的，写法见 settings.md
id = "topic"
label = "主题"
required = true

[[notify.field]]
id = "server"
label = "服务器"
default = "https://ntfy.sh"
endpoint = true        # 改了它，令牌要重填

[[notify.field]]
id = "token"
label = "访问令牌"
kind = "secret"
```

一个插件可以有几个 `[[notify]]`。同一个渠道用户可以加几个去处，各填各的，所以地址、令牌写成 `field`，不写成插件的设置。

## 代码

```js main.js
const { fail, fetch, serve } = require("./kuai.js");

serve({
  async "notify.send"({ values: { server, topic, token }, notice }) {
    const { host } = new URL(server);
    let reply;
    try {
      reply = await fetch(new URL(encodeURIComponent(topic), server), {
        method: "POST",
        headers: token ? { Authorization: `Bearer ${token}` } : {},
        body: [notice.title, notice.text].filter(Boolean).join("\n"),
        signal: AbortSignal.timeout(20_000),
      });
    } catch (err) {
      const why = err.cause?.message ?? err.message;
      throw fail(`无法连接 ${host}：${why}`, { en: `Cannot connect to ${host}: ${why}` });
    }
    if (!reply.ok) throw fail(`${host} 拒收：HTTP ${reply.status}`, { en: `${host} refused it: HTTP ${reply.status}` });
  },
});
```

## 消息

### `notify.send`

往一个去处发一件事。

```json
{"jsonrpc": "2.0", "id": 2, "method": "notify.send", "params": {
  "channel": "ntfy",
  "values": {"topic": "kuai-7f3a", "server": "https://ntfy.sh", "token": "tk_…"},
  "notice": {
    "seq": 12,
    "kind": "ask",
    "at": 1797870190856,
    "host": "dev-server",
    "session": {"id": "t12", "name": "修登录", "program": "claude", "cwd": "/home/me/app"},
    "title": "修登录：等待确认",
    "text": "运行 npm test"
  }
}}
{"jsonrpc": "2.0", "id": 2, "result": {}}
```

- `channel` 是 `[[notify]]` 的 `id`；`values` 是这个去处填的，没填的给默认值。
- `notice.title`、`notice.text` 是写好的两行，照用户给这个去处选的语言。一般原样发出去就行；`text` 可能没有。
- `notice.kind` 是哪一类：`ask`（等待确认或回答）、`done`（会话有新回复）、`task_done`（定时任务完成）、`task_failed`（定时任务未能运行），或插件的类型（`disk-watch/low`）。渠道分轻重的照它定；不认得的当普通的发。
- `seq` 在这台主机上从 1 起、不重复，可以用来去重。用户点「测试」发的 `seq` 是 0、`kind` 是 `ask`，没有 `session`。
- `at` 是什么时候发生的（1970 年以来的毫秒数），`host` 是哪台主机。

有 `session`（哪个会话）的带会话，和定时任务有关的带 `task`：

```json
{"jsonrpc": "2.0", "id": 3, "method": "notify.send", "params": {
  "channel": "ntfy",
  "values": {"topic": "kuai-7f3a", "server": "https://ntfy.sh"},
  "notice": {
    "seq": 13,
    "kind": "task_done",
    "at": 1797870480112,
    "host": "dev-server",
    "session": {"id": "t15", "name": "每日巡检", "program": "codex", "cwd": "/srv/app"},
    "task": {"id": "task1797871210983", "name": "每日巡检", "run": "r41"},
    "title": "定时任务「每日巡检」：已完成",
    "text": "没有发现异常。"
  }
}}
{"jsonrpc": "2.0", "id": 3, "error": {
  "code": -32000,
  "message": "ntfy.example.com 拒收：HTTP 403 forbidden",
  "data": {"en": "ntfy.example.com refused it: HTTP 403 forbidden"}
}}
```

## 时限和出错

- 30 秒。自己的网络请求定短一些（`ntfy` 是 20 秒），超时才说得出原因。
- 没发出去就报错：kuaid 隔 10 秒、60 秒各再试一次，还不行就放下。`message` 显示在这个去处下面，发成了一次才消失，所以写清楚是什么原因、要改哪里。
- `message` 会进日志、发给各端：不要带令牌，地址里有令牌的（Telegram 这样的）也不要整个写上；对方回的内容挑要紧的一句，不要原样转。
- 同一件事可能发两次：对方收到了、回答没赶上。
- 主机设了代理时，环境变量里有 `HTTPS_PROXY` 这些，见 [protocol.md](protocol.md#起进程)。

## 调试

```sh
kuai plugin call . notify.send '{"channel": "ntfy", "values": {"topic": "kuai-7f3a", "server": "https://ntfy.sh"}, "notice": {"seq": 0, "kind": "ask", "at": 0, "host": "", "title": "测试"}}'
kuai plugin dev .
kuai notify types                             # 有哪些渠道、各要填什么
kuai notify add ntfy topic=kuai-7f3a --on all
kuai notify test n1                           # 发一条测试的，发不出去写出原因
kuai notify list                              # 各个去处最近一次的错
```
