# 消息的收发

插件是一个独立的进程，和 kuaid 在标准输入输出上说话。用 [`sdk/kuai.js`](../sdk/kuai.js) 写的，这一篇的大半（断行、握手、心跳、取消、报错的写法）它都替你做了；换别的语言写时照这里来。

## 起进程

- 用到才起，照清单的 `run`，在插件的目录里起。第一个词是目录里的文件就用它，不是的照 PATH 找。
- 环境变量：`KUAI_PLUGIN_DIR` 是插件的目录，`KUAI_PLUGIN_DATA` 是给它放数据的目录（更新插件时留着），`PATH` 和用户登录 shell 里的一样。主机设了代理的，带着 `HTTP_PROXY` 这些变量，另有 `NODE_USE_ENV_PROXY=1`（Node.js 22.21、24.5 起，`fetch` 才照着走代理）。
- 没人用 10 分钟后结束。清单写了 `resident = true` 的、有任务挂着它的触发器的一直跑着。
- 要它退出时，kuaid 关掉它的标准输入，等半秒，还在就连同它起的子进程一起结束。读到输入结束就该退：开着端口、定时器的要自己调退出。
- 插件的目录不要写：文件变了要重新确认才能用。

## 一行一条

标准输入输出上一行一条 JSON，UTF-8，格式是 JSON-RPC 2.0。两边都能发：

- **请求**带 `id`，要有回答：`result` 或 `error`，`id` 照抄。回答不用照先后。
- **通知**不带 `id`，不用回。

只在 `\n` 处断行（正文里可能有 U+2028 这样的字符，有的语言的「读一行」会在那里断开）。标准输出只写协议，日志写到标准错误输出。不认得的字段忽略；kuaid 以后会加新的。

## 握手

起来以后的第一条。回了才算起来，最多等 30 秒；费时的准备放到回了以后做。

```json
{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocol": 4, "kuaid": "2.24.0", "os": "linux"}}
{"jsonrpc": "2.0", "id": 1, "result": {"protocol": 4, "lanes": {"watch": 4}}}
```

- `protocol` 是协议号，两边要一样，清单里写的也是它。
- `os`：`linux`、`macos`、`windows`。
- 有设置的插件另带 `settings`，见 [settings.md](settings.md)。
- `lanes.watch`：同时最多给几个请求，不写是 4。多的 kuaid 排着，排队的时间不算进时限。

## 心跳

kuaid 每 10 秒发一次，照抄 `n` 回去。连着 3 次没回算卡死了：结束它，下次用到时重起。做得久的事不要挡住读输入。

```json
{"jsonrpc": "2.0", "method": "ping", "params": {"n": 12}}
{"jsonrpc": "2.0", "method": "pong", "params": {"n": 12}}
```

## 出错

`message` 是给人看的一句话，写清原因和怎么办；英文的放在 `data.en`，界面是英文时用它。

```json
{"jsonrpc": "2.0", "id": 7, "method": "preview.open", "params": {"path": "/home/me/a.ipynb", "limit": 2097152, "purpose": "view", "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 7, "error": {"code": -32009, "message": "不是 Jupyter 笔记本", "data": {"en": "Not a Jupyter notebook"}}}
```

| 码 | 什么时候用 | SDK 里 |
|---|---|---|
| `-32601` | 没有这个方法 | `NO_METHOD` |
| `-32602` | 参数不对 | `BAD_PARAMS` |
| `-32000` | 别的错，不写就是它 | `OTHER` |
| `-32001` | 这个版本、这种情形做不了 | `UNSUPPORTED` |
| `-32002` | 程序的画面、回答不是预期的样子 | `UNEXPECTED` |
| `-32003` | 没等到 | `TIMEOUT` |
| `-32004` | 没登录 | `LOGIN` |
| `-32005` | 请求里的 `at` 过期了 | `STALE` |
| `-32006` | 正忙 | `BUSY` |
| `-32007` | 取消了 | `CANCELLED` |
| `-32009` | 文件坏了，或不是那种格式 | `BROKEN` |
| `-32010` | 文件太大 | `TOO_BIG` |
| `-32011` | 文件加了密 | `LOCKED` |
| `-32012` | 要的那一样不存在 | `MISSING` |
| `-32013` | 没有权限 | `DENIED` |
| `-32014` | 已经有了 | `EXISTS` |

清单里声明了、可以不做的方法回 `-32601` 或 `-32001`，kuaid 当没有这个功能处理，不当出错。

## 时限

过了时限 kuaid 就不等了，用户看到「没有响应」。

| | |
|---|---|
| `view` | 1 秒 |
| `locate`、`session.open`、`records.read`（`mode` 不是 `open` 的）、`files.list`、`files.stat` | 10 秒 |
| `notify.send`、`events.push`、`trigger.watch`、`trigger.unwatch` | 30 秒 |
| `caps`、`quota` | 100 秒 |
| `files.get` | 写的文件 30 秒没变大 |
| 别的，`records.read` 第一次读 | 60 秒 |

## 取消

不等了的请求，kuaid 发一条 `cancel`，`id` 是那个请求的。停手，回 `-32007`；来不及停的照常回，没人看。

```json
{"jsonrpc": "2.0", "method": "cancel", "params": {"id": 7}}
```

SDK 里是处理函数的第二个参数里的 `signal`（`AbortSignal`），直接交给 `fetch`、`spawn`。现在的 kuaid 只对 `files.get` 发；别的先写上，以后不用改。

## 日志

写到标准错误输出就行，进 kuaid 的日志（`kuai log`）；开发模式下 `kuai plugin log <名字> -f` 也看得到。也可以发通知：

```json
{"jsonrpc": "2.0", "method": "host.log", "params": {"text": "已连接服务器"}}
```

不要写密码、令牌、对话的内容。

## 问 kuaid

插件也能发请求，方法以 `host.` 开头，一秒内有回答。不认得的回 `-32601`。

### `host.sessions`

这台主机上现在的会话。

```json
{"jsonrpc": "2.0", "id": 1, "method": "host.sessions", "params": {}}
{"jsonrpc": "2.0", "id": 1, "result": {"sessions": [
  {"id": "t12", "name": "修登录", "cwd": "/home/me/app", "program": "claude", "status": "running"},
  {"id": "t13", "name": "app 1", "cwd": "/home/me/app", "program": "", "status": null}
]}}
```

`program` 空的是里面没跑 AI 程序。`status`：`starting`、`idle`、`running`、`waiting`（在等人回答）、`stopped`、`failed`；没连着对话的是 `null`。

### 别的

| | |
|---|---|
| `host.notice` | 报一件事，见 [notice.md](notice.md) |
| `records.dirty`（通知） | 对话的记录变了，见 [session.md](session.md) |
| `trigger.fired`（通知） | 触发器该运行了，见 [trigger.md](trigger.md) |

## SDK

[`kuai.js`](../sdk/kuai.js) 一个文件，Node.js 18 以上，不依赖别的包。`kuai plugin new` 生成的插件里就有一份，原样留着、不要改。

```js
const { codes, fail, serve, settings } = require("./kuai.js");

serve({
  // 方法名 → 处理函数，可以是 async。没东西可回就不回
  async "command.run"({ target }, { signal }) {
    const reply = await fetch(settings.server, { signal });
    if (!reply.ok) throw fail("服务器未响应", { code: codes.TIMEOUT, en: "The server did not respond" });
    return { message: target.path };
  },
}, {
  start: async () => {},                   // 握手前先做的：起本机的服务。抛错就是起不来
  on: { "session.close": ({ at }) => {} },  // kuaid 发的通知
  lanes: { watch: 1 },                     // 一次只做一件；不写同时 4 件
});
```

| | |
|---|---|
| `settings` | 设置里现在填的 |
| `fail(message, {code, en})`、`codes` | 给人看的错 |
| `log(…)` | 写日志。`console.log` 也改到了日志里 |
| `sessions()`、`notice({kind, title, text, title_en, text_en})` | 问 kuaid |
| `fired(key, summary)`、`dirty(at)` | 触发器该运行了、记录变了 |
| `ask(method, params, ms)`、`notify(method, params)` | 别的请求、通知 |
| `PROTOCOL` | 协议号 |
| `dataDir()`、`load(name, fallback)`、`save(name, value)` | 数据目录，读写里面的 JSON 文件 |

## 用 Rust 写

依赖 Kuai 仓库里的 `fr-plugin`（git 依赖），实现 `fr_plugin::serve::Agent`（没写的方法回「不支持」），`main` 里调 `fr_plugin::serve::serve`。随 Kuai 提供的几个都是这样写的，最小的是 [`builtin/notify`](../builtin/notify)。

各条消息的类型在 [`proto.rs`](../../crates/fr-plugin/src/proto.rs)，清单的在 [`manifest.rs`](../../crates/fr-plugin/src/manifest.rs)。`plugins/docs/` 里的例子都由测试照这些类型核对过。
