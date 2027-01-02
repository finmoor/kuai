# 消息的收发

插件是一个独立的进程，和 kuaid 在标准输入输出上说话。用 [SDK](#sdk)（Node.js、Python）写的，这一篇的大半（断行、握手、心跳、取消、报错的写法）它都替你做了；换别的语言写时照这里来。

## 起进程

- 用到才起，照清单的 `run`，在插件的目录里起。第一个词是目录里的文件就用它，不是的照 PATH 找。写 `python3` 就行：Windows 上只有 `python`、`py` 的也找得到。
- 环境变量：`KUAI_PLUGIN_DIR` 是插件的目录，`KUAI_PLUGIN_DATA` 是给它放数据的目录（更新插件时留着），`KUAI_BIN` 是 `kuai` 命令的完整路径（要用命令行做的事运行它，不要写死 `kuai`），`PATH` 和用户登录 shell 里的一样。主机设了代理的，带着 `HTTP_PROXY` 这些变量，另有 `NODE_USE_ENV_PROXY=1`（Node.js 22.21、24.5 起，`fetch` 才照着走代理）；代理改了，没有请求在做、没有连接和文件开着时重新起它。
- 没人用 10 分钟后结束。清单写了 `resident = true` 的、有任务挂着它的触发器的、有东西开着的（看着的压缩包）一直跑着；请求没做完不算没人用。
- 要它退出时，kuaid 关掉它的标准输入，等半秒，还在就结束它。读到输入结束就该退：开着端口、定时器的要自己调退出。它起的子进程跟着它一起结束，要留下来的活别放在插件里；脱离了它的后台服务（`detached`），别的程序正连着的留下。
- 插件的目录不要写：文件变了要重新确认才能用。

## 一行一条

标准输入输出上一行一条 JSON，UTF-8，格式是 JSON-RPC 2.0。两边都能发：

- **请求**带 `id`，要有回答：`result` 或 `error`，`id` 照抄。回答不用照先后。
- **通知**不带 `id`，不用回。

写法上：

- 只在 `\n` 处断行：正文里可能有 U+2028 这样的字符，有的语言的「读一行」会在那里断开。
- 一行最多 64 MB，超过的 kuaid 结束这个插件。
- 标准输出只写协议，日志写到标准错误输出。混进去的别的字丢掉，写进日志：「往标准输出写了不是消息的一行」。
- 不认得的字段忽略；kuaid 以后会加新的。

## 握手

起来以后的第一条。回了才算起来，最多等 30 秒；费时的准备放到回了以后做。

```json
{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocol": 4, "kuaid": "2.24.0", "os": "linux"}}
{"jsonrpc": "2.0", "id": 1, "result": {"protocol": 4, "lanes": {"watch": 4, "act": 4}, "methods": ["command.run"]}}
```

- `protocol` 是协议号，两边要一样，清单里写的也是它。
- `os`：`linux`、`macos`、`windows`。
- 有设置的插件另带 `settings`，见 [settings.md](settings.md)。
- `lanes`：同时最多给几个请求，不写都是 4。`act` 是做得久的几种（`caps`、`carry.apply`、`carry.own`、`carry.sync`、`command.run`、`connect.open`、`files.get`、`files.put`、`files.remove`、`forge.create`、`oneshot`、`quota`、`quota.reset`、`reach.command`、`runner.done`、`runner.wrap`、`secret.get`、`secret.list`、`service.sync`、`sessions.search`、`step.run`、`view.action`），`watch` 是别的，各排各的。多的 kuaid 排着，排队的时间不算进时限；排了 30 秒还轮不到的不给了，用户看到「插件正忙」。
- `methods`：接了哪几个方法，SDK 会写上。`kuai plugin check` 拿它和清单对，写了 `[[command]]` 却没接 `command.run` 的提出来；不写的不查。

消息里没有的项可以不写，也可以写 `null`。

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
| `-32011` | 文件加了密；密码库还锁着 | `LOCKED` |
| `-32012` | 要的那一样不存在 | `MISSING` |
| `-32013` | 没有权限 | `DENIED` |
| `-32014` | 已经有了 | `EXISTS` |
| `-32015` | 到了用量上限 | `LIMIT` |

- 清单里声明了、可以不做的方法回 `-32601` 或 `-32001`，kuaid 当没有这个功能处理，不当出错。
- 回答的形状不对（类型不对、少了必填的），用户看到的是「`方法名` 的回答格式错误」，后面是哪里不对。多写的、拼错的键忽略，用户看不到：写的时候用 `kuai plugin call` 问一句，或者在开发模式下看 `kuai plugin log` 里 `·` 开头的行，写错的都提出来。
- `data.en` 是英文的说法。限流了的写 `data.retry_ms`，多少毫秒以后再来（见 [forge.md](forge.md#时限和出错)）。
- `message` 会显示给用户、写进日志：不要带密码、令牌，也不要原样转对方回的整段内容。kuaid 知道的那几样（密码类的设置、`host.keep` 里存的）会换成 `***`，用 Base64、URL 编码过的认不出来。

## 时限

过了时限 kuaid 就不等了，发 `cancel`，用户看到「没有等到回答」。等用户回答（[`host.ask`](#hostask)）的时间不算。

| | |
|---|---|
| `view` | 1 秒 |
| `mention.list`、`context.open` | 2 秒 |
| `carry.apply`、`carry.own`、`carry.sync`、`locate`、`session.open`、`records.read`（`mode` 不是 `open` 的）、`files.list`、`files.stat`、`field.options`、`view.select` | 10 秒 |
| `catalog.search` | 20 秒 |
| `notify.send`、`events.push`、`trigger.watch`、`trigger.unwatch`、`view.open` | 30 秒 |
| `caps`、`quota`、`quota.reset` | 100 秒 |
| `secret.get`、`secret.list` | 120 秒 |
| `act.aside` | 5 分钟 |
| `oneshot` | 300 秒没报 [`oneshot.output`](session.md#oneshotoutput) |
| `step.run` | 10 分钟 |
| `files.get`、`files.put`、`files.remove` | 30 秒没报[进度](#hostprogress)；`files.get` 写的文件在变大也算 |
| 别的，`records.read` 第一次读 | 60 秒 |

## 取消

不等了的请求（到了时限、用户取消了、发起的那一端断开了），kuaid 发一条 `cancel`，`id` 是那个请求的。停手，回 `-32007`；来不及停的照常回，没人看。回了以后（最多等 10 秒）它占的位置才让给下一个请求。`view.open`、`connect.open`、`files.open` 照常回了成功的，kuaid 再发一次对应的 `*.close`。

```json
{"jsonrpc": "2.0", "method": "cancel", "params": {"id": 7}}
```

SDK 里是处理函数的第二个参数里的 `signal`（`AbortSignal`），直接交给 `fetch`、`spawn`。

## 谁发起的

用户做了什么才有的请求带着 `by`：

```json
{"jsonrpc": "2.0", "id": 8, "method": "command.run", "params": {
  "command": "login",
  "target": {"kind": "repo", "path": "/home/me/app"},
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 8, "result": {"message": "已登录"}}
```

| | |
|---|---|
| `lang` | `zh-CN` 或 `en`：写给人看的字照它写 |
| `client` | 哪一端：`desktop`、`web`、`mobile`、`cli`。没人在场的（定时任务、kuaid 自己刷新）没有 |
| `ask` | 记号：中途问他、报进度时带回来，这个请求做完就作废。没人在场的没有；`files.get`、`files.put` 一直有，用来报进度 |

## 日志

写到标准错误输出就行，`kuai plugin log <名字> -f` 看得到，和收发的消息在一起；也进 kuaid 的日志（`kuai log`）。也可以发通知：

```json
{"jsonrpc": "2.0", "method": "host.log", "params": {"text": "已连接服务器"}}
```

不要写密码、令牌、对话的内容。控制字符、颜色转义会去掉。kuaid 的日志里一个插件一分钟最多记 20 行、一行 2 KB，多的只写少了几行；`kuai plugin log` 里是全的。

## 问 kuaid

插件也能发请求，方法以 `host.` 开头，除了要等人的 `host.ask`，一秒内有回答。不认得的回 `-32601`，同时问着的超过 32 件回 `-32006`。

### `host.ask`

做到一半问用户：验证码、选哪一个、确不确定。请求从哪一端来就在哪一端弹框，写明是哪个插件问的；命令行在终端里一格一格问。

```json
{"jsonrpc": "2.0", "id": 2, "method": "host.ask", "params": {
  "ask": "f0c1a9…",
  "title": "输入验证码",
  "text": "已发送到尾号 0137 的手机",
  "fields": [{"id": "code", "label": "验证码", "required": true}],
  "errors": {"code": "验证码不正确"},
  "confirm": "登录"
}}
{"jsonrpc": "2.0", "id": 2, "result": {"values": {"code": "402713"}}}
```

- `ask` 是正在做的那个请求的 `by.ask`。
- `fields` 和清单里的字段一个写法，见 [settings.md](settings.md)，最多 20 格，不能写 `source`；不写就是确认，点了确定回 `{"values": {}}`。
- `values`：先填上的（字段的编号 → 值），用户接着改；密码类的不收。字段的 `default` 只当灰字提示，空着时才用它。
- `errors`：上次填的哪几格不对，写在那一格下面。再问一次就行，不用报错；没带 `values` 的，除了密码都留着上次填的。
- `confirm`：按钮上的字，不写是「确定」。`title`、`text` 只当文字显示。
- 标题、每格的 `errors` 最多 200 个字，`text` 4000 个，`confirm` 30 个，多的截掉；换行只有 `text` 里留着。
- 用户取消了、没人在场、发起的那一端断开了都回 `-32007`：别接，让这个请求也这样结束。

```json
{"jsonrpc": "2.0", "id": 3, "method": "host.ask", "params": {"ask": "", "title": "确认覆盖？"}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32007, "message": "已取消", "data": {"en": "Canceled"}}}
```

### `host.progress`

通知：这个请求做到哪了，显示给发起的人。`total` 不知道就不写。`text` 是一行，最多 200 个字；报得再勤，0.1 秒只转一次，做完那次（`done` 等于 `total`）总会转。

```json
{"jsonrpc": "2.0", "method": "host.progress", "params": {"ask": "f0c1a9…", "text": "正在下载", "done": 12, "total": 40}}
```

### `host.keep.get`、`host.keep.set`、`host.keep.delete`

插件自己要存的密码、令牌（登录换来的），放系统的密钥库里，别写进数据目录。各个插件只看得到自己的；卸载时选了删除数据的一起删。

```json
{"jsonrpc": "2.0", "id": 4, "method": "host.keep.set", "params": {"id": "session", "value": "eyJhbGci…"}}
{"jsonrpc": "2.0", "id": 4, "result": {}}
{"jsonrpc": "2.0", "id": 5, "method": "host.keep.get", "params": {"id": "session"}}
{"jsonrpc": "2.0", "id": 5, "result": {"value": "eyJhbGci…"}}
{"jsonrpc": "2.0", "id": 6, "method": "host.keep.delete", "params": {"id": "session"}}
{"jsonrpc": "2.0", "id": 6, "result": {}}
```

- `id` 自己起，字母、数字和 `-`、`_`、`.`。`value` 是一段字，最多 64 KB。
- 没存过的 `get` 回 `{"value": null}`，`delete` 照样算成。

### `host.share.list`、`host.share.set`、`host.share.delete`

插件自己的数据，用户的几台主机共用一份：在一台上改了，别的主机几秒内也有。一条是一个编号加几格，没有的那几格不写。各个插件只看得到自己的；卸载时选了删除数据的一起删。

```json
{"jsonrpc": "2.0", "id": 7, "method": "host.share.set", "params": {"id": "p1", "value": {"name": "审查", "text": "只看改动", "old": null}}}
{"jsonrpc": "2.0", "id": 7, "result": {}}
{"jsonrpc": "2.0", "id": 8, "method": "host.share.list", "params": {}}
{"jsonrpc": "2.0", "id": 8, "result": {"items": {"p1": {"name": "审查", "text": "只看改动"}}}}
{"jsonrpc": "2.0", "id": 9, "method": "host.share.delete", "params": {"id": "p1"}}
{"jsonrpc": "2.0", "id": 9, "result": {}}
```

- `set` 只写变了的格子：没写的不动，写 `null` 的去掉。两台同时改同一条，格子不同的都留下，同一格取后改的。整条重写会盖掉别的主机刚改的。
- `id` 自己起，字母、数字和 `-`、`_`、`.`。几台主机会各自加同样的内容时，用内容的散列当编号，合起来只有一条。
- 一条最多 256 KB，一个插件最多 1000 条、4 MB，超过的回 `-32010`。大的、只对这台主机有意义的（缓存、路径）放数据目录。
- 明文保存。密码、令牌用 `host.keep.set`，它只在这台主机上。

别的主机上改的换上以后，正在运行的插件收到通知 `share.changed`；自己改的不通知。

```json
{"jsonrpc": "2.0", "method": "share.changed", "params": {"ids": ["p1"]}}
```

### `host.sessions`

这台主机上现在的会话。

```json
{"jsonrpc": "2.0", "id": 1, "method": "host.sessions", "params": {}}
{"jsonrpc": "2.0", "id": 1, "result": {"sessions": [
  {"id": "t12", "name": "修登录", "cwd": "/home/me/app", "program": "claude", "status": "running"},
  {"id": "t13", "name": "app 1", "cwd": "/home/me/app", "program": "", "status": null}
]}}
```

`program` 空的是里面没跑 AI 程序。`status`：`starting`、`idle`、`running`、`waiting`（在等人回答）、`stopped`、`failed`、`unsent`（程序起来了，第一句话没发出去）；没连着对话的是 `null`。

### `host.mcp.list`、`host.skill.list`

用户在 Kuai 里加的 MCP 服务、技能，只读。要加的写进清单（[`[[mcp]]`](mcp.md)、[`[[skill]]`](skill.md)）。

```json
{"jsonrpc": "2.0", "id": 10, "method": "host.mcp.list", "params": {}}
{"jsonrpc": "2.0", "id": 10, "result": {"servers": [
  {"id": "m8k2", "name": "数据库", "off": ["codex"]},
  {"id": "team-kit/team-docs", "name": "团队文档", "plugin": "team-kit"}
]}}
{"jsonrpc": "2.0", "id": 11, "method": "host.skill.list", "params": {}}
{"jsonrpc": "2.0", "id": 11, "result": {"skills": [
  {"id": "release", "name": "release", "about": "发布新版本。用户说「发版」「发布」时使用"}
]}}
```

- `plugin` 是带来它的插件，用户自己加的没有。`off` 是用户关掉的程序。
- 命令、网址、密钥都不给。

### `host.memory.*`

读写[项目记忆](memory.md)，清单里要写 `[grant] memory`。

### 别的

| | |
|---|---|
| `host.notice` | 报一件事，见 [notice.md](notice.md) |
| `carry.lost`（通知） | 登记在后台服务里的 MCP 没了，见 [carry.md](carry.md) |
| `records.dirty`（通知） | 对话的记录变了，见 [session.md](session.md) |
| `trigger.fired`（通知） | 触发器该运行了，见 [trigger.md](trigger.md) |
| `step.output`（通知） | 任务步骤的输出，见 [step.md](step.md) |
| `oneshot.output`（通知） | 一次性问答写出来的答案，见 [session.md](session.md#oneshotoutput) |
| `trigger.state`（通知） | 触发器盯不了了、又好了，见 [trigger.md](trigger.md) |
| `connect.state`（通知） | 打开着的连接断了、又连上了，见 [connect.md](connect.md#connectstate) |
| `view.changed`（通知） | 页面、面板的内容变了，见 [page.md](page.md) |

## SDK

各是一个文件，不依赖别的包。`kuai plugin new` 生成的插件里就有一份，原样留着、不要改。

### Node.js

[`kuai.js`](../sdk/kuai.js)，Node.js 18 以上。

```js
const { codes, fail, fetch, serve, settings } = require("./kuai.js");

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
  closing: () => {},                       // 要停了：还攒着没说、没存的，半秒内做完
  lanes: { watch: 1, act: 1 },             // 各道一次只做一件；不写同时 4 件
});
```

| | |
|---|---|
| `settings` | 设置里现在填的 |
| `fail(message, {code, en, retry})`、`codes` | 给人看的错。`retry` 是 `data.retry_ms` |
| `log(…)` | 写日志。`console.log` 也改到了日志里 |
| `sessions()` | 现在有哪些会话 |
| `notice({kind, title, text, title_en, text_en})` | 报一件事，回有没有人收 |
| `memory.projects()`、`memory.search(dir, query)`、`memory.read(dir, name)`、`memory.save(dir, note)`、`memory.archive(dir, name, rev)` | [项目记忆](memory.md) |
| `askUser(by, {title, text, fields, values, errors, confirm})` | 问用户，回各格的值 |
| `progress(by, {text, done, total})` | 做到哪了 |
| `keep.get(id)`、`keep.set(id, value)`、`keep.delete(id)` | 插件自己的密码、令牌 |
| `run(command, args, {signal, timeout, cwd, env, input, encoding})` | 运行别的程序，见[下面](#运行别的程序) |
| `fetch(url, init)` | 同全局的 `fetch`，另外 10080、6666 这些端口也连。[浏览器不肯连的端口](https://fetch.spec.whatwg.org/#port-blocking)，全局的也不连，报 `bad port` |
| `pages({编号: {show, actions, every, close}})` | 页面、面板，见 [page.md](page.md#消息) |
| `webPage(handler, {height, socket})` | 开一个网页，见[下面](#给一个网页) |
| `webSocket(req, socket, head)` | 接下网页来的 WebSocket，见[下面](#给一个网页) |
| `fired(key, summary, at)`、`trouble(key, err)` | 触发器该运行了；盯不了了（好了再叫一次，不带 `err`） |
| `output(key, text)` | 任务步骤的输出，接在后面 |
| `dirty(at)` | 记录变了 |
| `ask(method, params, ms)`、`notify(method, params)` | 别的请求、通知 |
| `PROTOCOL` | 协议号 |
| `dataDir()`、`load(name, fallback)`、`save(name, value)` | 数据目录，读写里面的 JSON 文件，见[下面](#存数据) |

### Python

[`kuai.py`](../sdk/kuai.py)，Python 3.9 以上，只用标准库。`kuai plugin new <目录> --lang python` 生成的用它。

```python
import urllib.request

from kuai import codes, fail, log, serve, settings


def run(params, stop):  # 不用 stop 的只写 params
    stop.check()        # 已经取消了就到这里为止
    try:
        with urllib.request.urlopen(settings["server"], timeout=10):
            return {"message": params["target"]["path"]}
    except OSError:
        raise fail("服务器未响应", code=codes.TIMEOUT, en="The server did not respond")


serve(
    {"command.run": run},             # 方法名 → 函数。没东西可回就不回
    start=lambda init: log("启动"),    # 握手前先做的：起本机的服务。抛错就是起不来
    on={"session.close": lambda params: None},  # kuaid 发的通知，照先后一条条做
    closing=lambda: None,             # 要停了：还攒着没说、没存的，半秒内做完
    lanes={"watch": 1, "act": 1},     # 各道一次只做一件；不写同时 4 件，各在各的线程里
)
```

和上面那张表一一对应，名字换成 Python 的写法：

| | |
|---|---|
| `settings`、`PROTOCOL`、`sessions()`、`notice({…})`、`fired(key, summary, at)`、`trouble(key, err)`、`output(key, text)`、`dirty(at)`、`notify(method, params)` | 一样 |
| `fail(message, code, en, retry)`、`codes` | 拿去 `raise`。要接住的接 `Failure`，有 `code`、`en` |
| `log(…)` | 写日志。`print`、起的子程序打印的也到日志里 |
| `ask_user(by, {…})`、`progress(by, {…})` | 问用户，回各格的值；做到哪了 |
| `keep.get(id)`、`keep.set(id, value)`、`keep.delete(id)` | 没存过的 `get` 回 `None` |
| `ask(method, params, timeout)` | 别的请求，`timeout` 是秒 |
| `run(command, args, stop, timeout, cwd, env, input)` | 运行别的程序，见[下面](#运行别的程序)。`timeout` 是秒，回的 `stdout`、`stderr` 是字节 |
| `pages({编号: {…}})` | 页面、面板，见 [page.md](page.md#消息)；`every` 是秒，`show`、`actions` 收到的 `view` 带着 `view.target`、`view.item`、`view.by` |
| `web_page(handler, height)` | 开一个网页，见[下面](#给一个网页)。`handler` 是 `BaseHTTPRequestHandler` 的子类，回 `(web, close)` |
| `web_socket(handler)` | 接下网页来的 WebSocket：`recv()`、`send(what)`、`close()` |
| `data_dir()`、`load(name, fallback)`、`save(name, value)` | 数据目录，读写里面的 JSON 文件，见[下面](#存数据) |
| `Stop` | 处理函数的第二个参数：`is_set()`、`check()`，等的用 `wait(秒)`，返回真就是取消了 |

kuaid 起它时设了 `PYTHONUTF8`，读写文件默认是 UTF-8；不会在插件的目录里写 `__pycache__`。

## 存数据

`load`、`save` 读写数据目录里的 `<name>.json`。

- 没有这个文件时 `load` 回 `fallback`；文件在、读不了的（没有权限、被占用）抛错，不要当成空的接着存。
- 内容坏了的改名成 `<name>.json.broken`，用上一次存的（`<name>.json.bak`）；上一次的也没有，才回 `fallback`。
- `save` 先写好新的再换上，中途断电也留着完整的一份。存不了的抛错：把改动退回去，告诉用户没存上。

## 运行别的程序

`git`、`docker` 这样的用 SDK 的 `run`，回 `{file, code, stdout, stderr}`：

```js
const { fail, run, serve } = require("./kuai.js");

serve({
  async "command.run"({ target }, { signal }) {
    const { code, stdout, stderr } = await run("git", ["-C", target.path, "log", "-1", "--no-show-signature", "--format=%s"], { signal });
    if (code !== 0) throw fail(stderr.trim());
    return { message: stdout.trim() };
  },
});
```

- 带上 `signal`（Python 是 `stop`）：kuaid 不等了就结束它，连它起的一起。`timeout` 不写是 20 秒，到时候抛 `TIMEOUT`。
- 退出码不是 0 也照回，自己看 `code`。没有这个程序抛 `MISSING`；`command` 写几个的用头一个有的：`["docker", "C:\\Program Files\\Docker\\…\\docker.exe"]`。
- Windows 上 npm 装的命令（`.cmd`）写名字就行；它的参数里不能有引号、百分号、换行。
- `git` 的输出跟着用户的设置变。读它的加上 `--no-show-signature`（签了名的提交前面会多出几行）、`-c core.quotepath=false`（中文文件名）、`--no-ext-diff`，格式用 `--format` 写死。
- 只照 PATH 找，不认当前目录里同名的程序：仓库里的东西不能冒充 `git`。
- 自己起的话不要用同步的写法（`execSync`）：它没做完以前，整个插件什么都不回，会被当成卡死。

## 给一个网页

能放网页的功能点，回答里的 `web` 说它开在哪；页面由插件自己在本机的一个端口上提供。

| | |
|---|---|
| `port` | 端口。只听 127.0.0.1，避开[浏览器不肯连的](https://fetch.spec.whatwg.org/#port-blocking) |
| `path` | `/` 开头、`/` 结尾，头一段是每次新起的随机字，至少 16 个字母、数字：端口谁都连得到，靠它挡别的程序和别的网站，请求里没有它的一律拒绝 |
| `height` | 放在面板里的占多高（像素），不写由各端定 |

SDK 的 `webPage`（Python 的 `web_page`）都做了，`req.url` 已经去掉随机的那段：

```js
const kuai = require("./kuai.js");

const page = await kuai.webPage((req, res) => {
  res.setHeader("Content-Type", "text/html; charset=utf-8");
  res.end("<!doctype html><p>你好</p>");
}, { height: 240 });
// 回答里写 { web: page.web }，关的时候 page.close()
```

收 WebSocket 的加上 `socket`，里面调 `webSocket`，拿到一个双工流，一块是一条消息：

```js
const page = await kuai.webPage(handler, {
  socket(req, socket, head) {
    const ws = kuai.webSocket(req, socket, head);
    ws?.on("data", (text) => ws.write(`收到：${text}`));
  },
});
```

Python 的在 `do_GET` 里：`with kuai.web_socket(self) as ws:`，`ws.recv()` 等下一条，断了是 `None`。

电脑、手机把端口转到本地直接开，浏览器经 kuaid 转，看到的地址不一样：

- 页面里只用相对地址（`app.js`、`./save`，不是 `/app.js`），跳转也是，不能往上走（`..`）。WebSocket 这样写：`new WebSocket(new URL("ws", location.href.replace(/^http/, "ws")))`。
- 页面关在沙盒里：没有 Cookie、`localStorage`，不能弹窗、开新窗口，碰不到 Kuai 的页面，也调不了它的接口。要记的东西交给插件存。
- 经浏览器看的，请求里只有 `Accept`、`Accept-Encoding`、`Accept-Language`、`Content-Type`、`If-*`、`Last-Event-ID`、`Range`、`User-Agent` 和 `X-Plugin-` 开头的头，自己要带的用后一种；回答里的 `Set-Cookie` 和管缓存、管整个网站的头不转。
- 等着推消息的（SSE）、WebSocket 都通。插件退出又起来的，回新的端口和路径。

## 用 Rust 写

依赖 Kuai 仓库里的 `fr-plugin`（git 依赖），实现 `fr_plugin::serve::Agent`（没写的方法回「不支持」），`main` 里调 `fr_plugin::serve::serve`。随 Kuai 提供的几个都是这样写的，最小的是 [`builtin/notify`](../builtin/notify)。

各条消息的类型在 [`proto.rs`](../../crates/fr-plugin/src/proto.rs)，清单的在 [`manifest.rs`](../../crates/fr-plugin/src/manifest.rs)。`plugins/docs/` 里的例子都由测试照这些类型核对过。
