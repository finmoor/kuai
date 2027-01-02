# 会话

一家 AI 程序怎么启动、怎么接着上次的对话，终端里这次运行连着哪个对话，对话记在哪、怎么读。

有插件做这一组的程序才能开成「对话」：Kuai 不和程序的服务打交道，对话底下就是终端里的原生程序，显示的内容从它自己存的记录里读。没有的只在终端里用。往里发话、回答提问是另一组，见 [screen.md](screen.md)。

外挂插件：[`pi-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/pi-agent)、[`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)、[`antigravity-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/antigravity-agent)（会话号用 kuaid 认出来的）。随 Kuai 提供的三家在 [`claude`](../builtin/claude)、[`codex`](../builtin/codex)、[`opencode`](../builtin/opencode)。

## 清单

```toml
[agent]
for = "pi"                       # 哪家程序，见 program.md

[[agent.group]]
id = "session"
ranges = [{ since = "1.0.0" }]   # 能用的程序版本，见 program.md
features = [                     # 做哪几样，没列的就是不做
  { id = "launch" },
  { id = "resume" },
  { id = "locate" },
  { id = "records" },
  { id = "records.image" },
  { id = "sessions.list" },
  { id = "sessions.search" },
  { id = "oneshot" },
  { id = "handoff.path" },
  { id = "caps" },
]

[program]                        # 程序表里没有的程序才写，见 program.md
id = "pi"
name = "pi"
bins = ["pi"]
```

| 功能点 | 用在哪 | 没有时 |
|---|---|---|
| `locate` | 认出终端里这次运行连着哪个对话 | 连不上对话，只是个终端 |
| `records` | 显示、搜索、导出对话，定时任务的回答 | 同上 |
| `records.image` | 看对话里的图 | 图显示不了 |
| `launch` | 新建对话 | 只能自己在终端里起，起来了照样连得上 |
| `resume` | 定时任务的运行记录里「继续对话」 | 继续不了。休眠后恢复、归档的「继续」不靠它，照 `[program]` 的 `resume` |
| `handoff.path` | 把对话转交给别家程序 | 不能从它转交 |
| `carry`、`carry.sync`、`carry.own` | 带上用户在 Kuai 里加的 MCP 服务、会话所在的项目，见 [带上 MCP 服务和项目](carry.md) | 带不上 |
| `caps` | 新建对话时能选的模型、思考深度、权限模式，输入框的 `/` 菜单 | 没得选 |
| `sessions.list` | 「恢复会话」里列旧对话 | 列不出 |
| `sessions.search` | 在存着的全部对话里找字 | 搜索时没有这家 |
| `oneshot` | 问一句、答一句，写提交说明用 | 写提交说明时不能选它 |
| `service.sync` | 后台服务由几个窗口共用的程序：主机的代理、各账号的端口写进服务的配置 | 在 Kuai 以外启动的服务不经代理，第二个账号的服务起不来 |

先做 `locate` 和 `records`，别的一样一样加。

## 消息

会话的请求都带 `at`：`session` 是终端的编号，`run` 是这个终端里第几次运行 AI 程序（不分哪家，只增），`bind` 是这次运行连着的第几个对话，`serve` 是这一组第几次接手。四样合起来是这次运行的记号：原样存、原样带，不用解释。不认得它（进程刚重起，没收到过它的 `session.open`）就回 `-32005`，kuaid 会重新 `session.open`。

### `session.open`

终端里起了这家程序。插件重起、换成这个插件做时，正在跑的也重新来一次。

```json
{"jsonrpc": "2.0", "id": 2, "method": "session.open", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "group": "session",
  "ctx": {
    "os": "linux",
    "home": "/home/me",
    "cwd": "/home/me/app",
    "program": "pi",
    "argv": ["pi", "--thinking", "low"],
    "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"},
    "user": {"root": false}
  },
  "pid": 4242,
  "started": 1797870100000,
  "argv": ["pi", "--thinking", "low"],
  "title": ""
}}
{"jsonrpc": "2.0", "id": 2, "result": {}}
```

- 做了画面组的，那一组也来一次，`group` 是 `screen`，`ctx` 里没有 `env`。
- `pid` 是程序自己的进程（不是 shell，不是包装脚本），`argv` 是它的命令行，`started` 是它什么时候起的，查不到是 0。
- `ctx.cwd` 是终端开在哪；`ctx.env` 里只有说东西放在哪的几个变量（程序表里的，或 `[program.config]` 的 `env`、`also` 写的），是程序现在用的；没设的没有。`ctx.version` 是程序的版本，`locate` 报过才有。`ctx.user.root` 是不是管理员（有的程序不让管理员用某种权限模式）。
- `title` 是终端现在的标题，刚起来是空的。
- 在[运行环境](runner.md)里的多一个 `runner`，`conversation` 是启动时指定的会话号；没有 `pid`：里面的进程从外面看不见。有 `conversation` 的照它认，没有的（指定不了会话号的程序）照 `ctx.cwd` 里 `started` 以后动过的记录认。

```json
{"jsonrpc": "2.0", "id": 24, "method": "session.open", "params": {
  "at": {"session": "t14", "run": 1, "bind": 1, "serve": 1},
  "group": "session",
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": ["pi"], "user": {"root": false}},
  "started": 1797870100000,
  "argv": ["pi", "--session-id", "afb561dc-d9ef-4424-a1a5-924cf671e2e7"],
  "title": "",
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
  "runner": {"key": "k3f0c9d2a1b77", "cwd": "/home/me/app"}
}}
{"jsonrpc": "2.0", "id": 24, "result": {}}
```

- 回了才会来问别的，所以在这里把 `at.session`、`at.run` 和要用的几样记下来。`at.run` 比手上的大就是新的一次，上一次记的都不要。

### `session.close`

程序退出了、终端关了。通知，不用回。

在同一个终端里退出再启动的，上一次的这一条会在下一次的 `session.open` 之后才到：`at.run` 和手上的不一样就不管它。

```json
{"jsonrpc": "2.0", "method": "session.close", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "group": "session"
}}
```

### `locate`

这次运行连着哪个对话。没认出来时每 1 秒问一次，认出来以后每 3 秒一次；标题变了、`view` 说换了对话（`rebind`）、程序刚启动好时马上问。

```json
{"jsonrpc": "2.0", "id": 4, "method": "locate", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "title": "pi - app"
}}
{"jsonrpc": "2.0", "id": 4, "result": {
  "state": "bound",
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
  "records": {"file": "/home/me/.pi-work/sessions/app/afb561dc.jsonl"},
  "sure": true,
  "version": "1.2.0",
  "status": "idle"
}}
{"jsonrpc": "2.0", "id": 5, "method": "locate", "params": {
  "at": {"session": "t13", "run": 1, "bind": 1, "serve": 1},
  "title": ""
}}
{"jsonrpc": "2.0", "id": 5, "result": {"state": "pending"}}
{"jsonrpc": "2.0", "id": 28, "method": "locate", "params": {
  "at": {"session": "t15", "run": 1, "bind": 1, "serve": 1},
  "title": "",
  "conversation": "0f3c2f9e-6a35-4c1e-9d3b-0a1c5f7e2b44"
}}
{"jsonrpc": "2.0", "id": 28, "result": {
  "state": "bound",
  "conversation": "0f3c2f9e-6a35-4c1e-9d3b-0a1c5f7e2b44",
  "sure": true
}}
{"jsonrpc": "2.0", "id": 29, "method": "locate", "params": {
  "at": {"session": "t16", "run": 1, "bind": 1, "serve": 1},
  "title": "app",
  "open": ["01a2b06c-6659-7572-a55a-491caedb4428"],
  "elsewhere": ["01a2b06b-02f5-72c0-9d86-5fd8cc45d083"],
  "entered": 1798257335900
}}
{"jsonrpc": "2.0", "id": 29, "result": {
  "state": "bound",
  "conversation": "01a2b06c-6659-7572-a55a-491caedb4428",
  "sure": true
}}
```

- 参数里的 `conversation`：kuaid 照进程认出来的会话号，有就照它，不用自己再认。只有插件认不准的程序带着（现在是 `agy`），还没认出来时没有。
- 参数里的 `open`：这次运行开着的对话，后开的在后；`elsewhere`：别的进程开着的，不会是这次运行的。kuaid 照程序占着的锁文件认，只有写锁的程序有（现在是 `codex`）；都没有就是看不出。刚开的、没说过话的也在里面，可能还没有记录。
- 参数里的 `entered`：最近一次在这个终端里按回车的时刻（毫秒），没按过、不知道的没有。同一个目录里开着几个时，用来分清新的记录是谁的：开始写记录以前几秒按过回车的才是。
- `state`：`bound` 认出来了；`pending` 还认不出，过会再问；`ambiguous` 分不清是哪个；`gone` 原来连着的没了。
- `conversation` 是程序自己的会话号，恢复时照它。认出来以后又回了别的，就是在程序里换了对话。只能是字母、数字、`-`、`_`，最多 64 个字：要拼进命令行，别的样子不能休眠，归档的、定时任务的也不能继续。
- `records` 写记录在哪，格式自己定，kuaid 不看，存着以后放进 `ref` 带回来。
- `sure`：有没有把握没认反（同一个目录里开着两个时）。没把握的照样显示，但不能休眠后恢复。
- `version` 是程序的版本，知道就写，清单的 `ranges` 照它挑。
- `status` 是程序自己登记的状态：`idle`、`busy`、`waiting`。没有就不写，照画面和记录判断。
- `loose`：这次运行能换到「完全访问」，程序因此在「规划」里也不拦（照启动参数看）。模式菜单里「规划」的说明会写明。

程序按进程登记会话号的（在一个文件里写着「进程 4242 是哪个会话」）照登记认最准；没有的照命令行里写的会话号，再照进程起来以后新建的记录文件。

### `bind.set`

连着的对话定下来了、换了。通知，`at` 是新的，之后的请求都带它。

```json
{"jsonrpc": "2.0", "method": "bind.set", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7"
}}
```

### `records.read`

读对话的记录。运行中的带 `at`；没在跑的（归档、休眠的）带 `ref`。

```json
{"jsonrpc": "2.0", "id": 6, "method": "records.read", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "mode": "open",
  "limit": 300
}}
{"jsonrpc": "2.0", "id": 6, "result": {
  "state": "ok",
  "gen": "k3-1",
  "tail": "1:0",
  "head": "0",
  "more_before": false,
  "open_turn": false,
  "watched": true,
  "info": {"turn": 1, "model": "acme/big", "effort": "low", "mode": "edits", "title": "修登录",
           "cwd": "/home/me/app", "context": {"used": 18400, "max": 200000}},
  "items": [
    {"id": "u1", "rev": 1, "turn": 1, "at": 1797870100000, "status": "done", "kind": "user", "text": "跑一下测试"},
    {"id": "a1.0", "rev": 1, "turn": 1, "at": 1797870102000, "status": "done", "kind": "reasoning", "text": "先看怎么跑。"},
    {"id": "c1", "rev": 2, "turn": 1, "at": 1797870104000, "end": 1797870109000, "status": "done",
     "kind": "command", "command": "npm test", "output": "12 passing\n", "exit": 0},
    {"id": "a2.0", "rev": 1, "turn": 1, "at": 1797870110000, "status": "done", "kind": "assistant", "text": "全过了。"},
    {"id": "t1", "rev": 1, "turn": 1, "at": 1797870110000, "end": 1797870110000, "status": "done",
     "kind": "turn", "ms": 10000, "stop": "done"}
  ]
}}
```

读法有三种，`mode` 说是哪种：

| `mode` | 要什么 | 带着 |
|---|---|---|
| `open` | 最近的 `limit` 条 | |
| `tail` | 上次以后新增的、改了的 | 上次回的 `gen`、`tail` |
| `before` | 更早的一页 | 上次回的 `gen`、`head` |

```json
{"jsonrpc": "2.0", "id": 9, "method": "records.read", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "mode": "tail",
  "gen": "k3-1",
  "tail": "1:0",
  "limit": 300
}}
{"jsonrpc": "2.0", "id": 9, "result": {
  "state": "ok",
  "gen": "k3-1",
  "tail": "2:1",
  "open_turn": true,
  "watched": true,
  "info": {"turn": 2, "model": "acme/big",
           "queued": [{"id": "q1", "at": 1797870205000, "text": "顺便把说明改了", "images": 1}],
           "subs": [{"id": "helper-1", "name": "helper", "title": "查登录页的调用方", "at": 1797870202000,
                     "steps": 3, "last": 1797870204000}]},
  "items": [
    {"id": "u2", "rev": 1, "turn": 2, "at": 1797870200000, "status": "done", "kind": "user", "text": "再跑一次"},
    {"id": "c2", "rev": 1, "turn": 2, "at": 1797870203000, "status": "running", "kind": "command", "command": "npm test"}
  ]
}}
{"jsonrpc": "2.0", "id": 10, "method": "records.read", "params": {
  "ref": {
    "program": "pi",
    "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
    "origin": {"config_dir": "/home/me/.pi-work", "cwd": "/home/me/app"},
    "records": {"file": "/home/me/.pi-work/sessions/app/afb561dc.jsonl"}
  },
  "mode": "before",
  "gen": "k3-1",
  "head": "420",
  "limit": 500
}}
{"jsonrpc": "2.0", "id": 10, "result": {
  "state": "ok",
  "gen": "k3-1",
  "head": "0",
  "more_before": false,
  "items": [
    {"id": "u0", "rev": 1, "turn": 1, "at": 1797860100000, "status": "done", "kind": "user", "text": "先看看目录"}
  ]
}}
```

- `tail`、`head` 是自己定的位置，kuaid 原样带回来。`more_before` 是 `head` 前面还有没有。
- 一条改了（命令有了输出）就把它的 `rev` 加一、整条再给一次；`rev` 没变大的 kuaid 当没变。
- `gen` 是这份记录的代次。记录被重写、退回前面另起一支、插件重起以后换一个新的：kuaid 看到对不上，会丢掉手上的，重新 `open`。
- `open_turn`：最后一轮还没写完。
- `state`：`ok`；`busy` 暂时读不了（库锁着），过会再来；`cursor` 位置认不得了，会重新 `open`；`gone` 记录没了。
- `info` 是对话的情况，知道几样写几样：到第几轮、模型、思考深度、权限模式、标题、工作目录、上下文用了多少（`max` 不知道写 0）。`queued` 是干活时说的、排着队还没交给模型的话，先排的在前；`at` 是排上的时刻，`images` 是附了几张图。记录里只写着排上了一句、没写内容的，`text` 留空：从对话发的由 kuaid 补上，别的不显示。记录里看得出来的才写，没有在排的写 `[]`；不写的，经对话发出去的由 kuaid 记着。交给模型以后从这里去掉，另出一条 `user`。
- `info.subs` 是派出去、还在跑的子任务，先派的在前，列在输入框上面，点进去看它自己的对话。`id` 是自己定的编号；`name` 是给它起的名字，没有不写；`title` 是派它做什么；`at` 是什么时候派的；`steps` 做了几步；`last` 是它最近一次动的时刻：程序启动以后没动过的不列（上次没做完就退出了）。没有在跑的写 `[]`，看不出来的不写。
- `info.background` 是放到后台、还没跑完的命令，先起的在前：`{"id": "b1", "at": 1797870203000}`，`id` 是自己定的编号，`at` 是什么时候起的。跑完了程序会自己接着干：列着的时候会话不算闲置，定时任务不结束它，终端不休眠。跑完的、停掉的从这里去掉；没有的写 `[]`，看不出来的不写。
- `info.later` 是程序问了、没停下来等，还没答的几题，先问的在前：`{"id": "q1", "text": "每天几点备份？", "options": [{"label": "凌晨 3 点"}, {"label": "中午"}], "other": true, "at": 1797870206000}`。`other` 是能自己写，`multi` 是能选几个，`at` 是什么时候问的。各端出成一张提问的卡片，不耽误接着发话。答了的从这里去掉；没有的写 `[]`，看不出来的不写。怎么答见 [screen.md](screen.md#问了不等的提问)。
- 请求里带 `sub` 的，读的是这个编号的子任务自己的对话，写法一样：派它的话当成 `user`。不要回 `watched`，看着的时候 kuaid 1 秒来问一次。不是这个对话派出去的回 `-32602`。`records.image` 也带着它。
- `ref` 里的 `records` 不一定指着文件（休眠、归档了的，是 `config.resolve` 回的，没回就没有）：照会话号和 `origin` 去找，`cwd` 是开在哪个目录，`config_dir` 是 `config.resolve` 回的。找不到的 `state` 回 `gone`。

每条是什么、各带什么见「[条目](#条目)」。

`watched`：这份记录插件自己盯着，变了会说（见下）。没有它时 kuaid 干活时 1 秒、闲着 3 秒来问一次；有它的 3 秒、30 秒。

记录是一行一条 JSON 的，用 SDK 的 [`jsonl.js`](#用-jsonljs-读) 读，上面这些都不用自己做。

### `records.dirty`

插件发的通知：盯着的记录变了，kuaid 马上来读。`at` 照 `records.read` 问来的那个。SDK：`kuai.dirty(at)`。

```json
{"jsonrpc": "2.0", "method": "records.dirty", "params": {"at": {"session": "t12", "run": 1, "bind": 1, "serve": 1}}}
```

### `records.image`

取对话里的一张图。`id` 是读记录时给它编的，运行中的带 `at`，没在跑的带 `ref`。回的 `data` 是 base64。

```json
{"jsonrpc": "2.0", "id": 11, "method": "records.image", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "id": "u3#0"
}}
{"jsonrpc": "2.0", "id": 11, "result": {"mime": "image/png", "data": "iVBORw0KGgo="}}
```

### `launch`

新建对话：要用的参数。回的是参数表，不是一行命令，怎么加引号是 kuaid 的事。

```json
{"jsonrpc": "2.0", "id": 12, "method": "launch", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": [], "command": "pi", "user": {"root": false}},
  "options": {"model": "acme/big", "effort": "high", "mode": "plan"}
}}
{"jsonrpc": "2.0", "id": 12, "result": {
  "argv": ["pi", "--session-id", "afb561dc-d9ef-4424-a1a5-924cf671e2e7", "--model", "acme/big", "--thinking", "high"],
  "with_prompt": {
    "argv": ["pi", "--session-id", "afb561dc-d9ef-4424-a1a5-924cf671e2e7", "--model", "acme/big", "--thinking", "high", "--", "{prompt}"]
  },
  "env": {"set": {"PI_QUIET": "1"}},
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
  "ready_ms": 60000,
  "refused": [{"option": "mode", "why": "pi 没有权限模式", "why_en": "pi has no permission modes"}]
}}
```

- `ctx.command` 是预设的命令，整条；`ctx.env` 是命令前面设的变量。用的是哪一套配置照它们认。
- `options` 里选了的才有：`model`、`effort`、`mode`、`tier`（速度档），值是 `caps` 里报的编号。命令里自己写着的权限参数：没另选时照它，不带 `mode`；另选了的，kuaid 先从命令里去掉（认[程序表](program.md)的 `args` 里「需要确认时」那四种的参数名）。
- `argv` 第一个是程序的名字，运行时换成预设的命令（用户可能写了配置目录、别的参数），后面的接上去。
- `with_prompt`：第一句话能当参数传的写它，`{prompt}` 放在最后，前面最多比 `argv` 多一个参数：`--`，或 `-p` 这样的（kuaid 在话前面补一个空格，免得以 `-` 开头的被当成选项）。不写、shell 里传不了的，kuaid 等程序停在输入框再贴进去，要有 `view`。
- `env.set` 加进终端的环境变量。
- `ready_ms`：从启动到连上对话最多等多久，不到 30 秒的按 30 秒。
- `refused`：选了、但这次用不上的，`why` 告诉用户为什么（`why_en` 是英文的）；有它就不启动。
- `conversation`：定得下来的会话号。
- 要在[运行环境](runner.md)里起的，请求里有 `runner`。`conversation` 是 kuaid 起的会话号，指定得了的照它启动、原样回；没有它的是命令里已经写明接哪个对话，不要再指定。连不上主机上的进程，用得到的目录写进 `mounts`：配置、登录、记录都在哪，没有的先建好。只能在终端里用的在 `refused` 里写 `chat`。

```json
{"jsonrpc": "2.0", "id": 25, "method": "launch", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": ["pi"], "user": {"root": false}},
  "options": {},
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
  "runner": {"key": "k3f0c9d2a1b77", "cwd": "/home/me/app"}
}}
{"jsonrpc": "2.0", "id": 25, "result": {
  "argv": ["pi", "--session-id", "afb561dc-d9ef-4424-a1a5-924cf671e2e7"],
  "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
  "mounts": [{"path": "/home/me/.pi/agent", "mode": "rw", "kind": "config"}]
}}
```

### `resume`

接着一个旧对话。多一个 `ref`（和读归档的一样），回的和 `launch` 一样。

```json
{"jsonrpc": "2.0", "id": 13, "method": "resume", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": [], "user": {"root": false}},
  "options": {},
  "ref": {
    "program": "pi",
    "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
    "origin": {"config_dir": "/home/me/.pi/agent", "cwd": "/home/me/app"}
  }
}}
{"jsonrpc": "2.0", "id": 13, "result": {"argv": ["pi", "--session-id", "afb561dc-d9ef-4424-a1a5-924cf671e2e7"]}}
```

会话号要当参数传，先查一遍样子，不像的报 `-32602`。

### `caps`

这家程序能选什么。结果存着：界面先照上次的列，过了 10 分钟的在后台重问。

```json
{"jsonrpc": "2.0", "id": 14, "method": "caps", "params": {
  "ctx": {
    "os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "pi",
    "argv": [], "command": "PI_CODING_AGENT_DIR=~/.pi-work pi", "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"},
    "user": {"root": false}
  }
}}
{"jsonrpc": "2.0", "id": 14, "result": {
  "models": [
    {"id": "acme/big", "name": "Big", "detail": "难的活用它", "efforts": ["low", "medium", "high"], "effort": "medium", "default": true,
     "tiers": [{"id": "priority", "name": "Fast", "detail": "快一倍，额度也多用一倍"}]},
    {"id": "acme/small", "name": "Small"}
  ],
  "modes": [{"id": "supervised"}, {"id": "edits", "default": true}, {"id": "plan"}],
  "commands": [
    {"name": "compact", "detail": "压缩对话", "hint": "[要点]"},
    {"name": "review", "detail": "看一遍改动", "skill": true}
  ],
  "steer": true,
  "tier": "priority"
}}
```

- 带 `"quiet": true` 的是提前问，没有人在等：要靠常驻的服务才答得出、它又没在跑的，不起它，回错误。
- 问的时候没有哪个会话在跑。要起程序去问的，照 `ctx.command`（预设的命令，整条；空的用程序的名字），在用户的主目录里跑。
- `models`：`id` 交给程序，`name`、`detail` 给人看。`efforts` 是能选的思考深度，不写就是不能选；`effort` 是默认的那个。`tiers` 是标准以外的速度档。
- `modes`：权限模式各家叫法不同，编号统一：`supervised` 每次确认，`edits` 自动接受修改，`auto` 自动，`full` 完全访问，`plan` 规划。程序没有的不写。`default` 标没另选时用的那种，都没标算第一种；预设的命令自己写着权限参数的，kuaid 改标成那一种。
- `commands`：`/` 菜单里列的，`skill` 是技能。
- `steer`：干活时发的话插进这一轮（`true`），还是等这一轮完了再看。
- 最外面的 `tier`：程序设置里现在的速度档，空着是标准。
- 没登录回 `-32004`，界面上请用户先登录。

### `sessions.list`

一个目录（`ctx.cwd`，空的是全部目录）下有过的对话，最近的在前，Kuai 之外开的也算。还有的回 `next`，下一页带在 `after` 里。

```json
{"jsonrpc": "2.0", "id": 15, "method": "sessions.list", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": [], "user": {"root": false}},
  "limit": 50,
  "after": "50"
}}
{"jsonrpc": "2.0", "id": 15, "result": {
  "sessions": [
    {
      "ref": {
        "program": "pi",
        "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
        "origin": {"cwd": "/home/me/app"},
        "records": {"file": "/home/me/.pi/agent/sessions/app/afb561dc.jsonl"}
      },
      "title": "跑一下测试",
      "updated": 1797870200000,
      "branch": "main"
    }
  ],
  "next": "100"
}}
```

标题从文件的开头、末尾找，不要整份读：记录能有几百 MB。标题空着的（没说过话）不列。`branch` 是最近一次说话时在哪个 Git 分支上，不知道就不写。程序自己的定时任务起的写 `"scheduled": true`：不算进要整理的会话。

### `sessions.search`

在存着的全部对话里找字，不限目录，Kuai 之外开的也算。照字面找，不分大小写，只看用户说的和程序答的；子代理的、不是人开的不算。

```json
{"jsonrpc": "2.0", "id": 18, "method": "sessions.search", "params": {
  "ctxs": [
    {"os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "pi", "argv": [], "user": {"root": false}},
    {
      "os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "pi",
      "argv": ["pi"], "command": "pi", "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"}, "user": {"root": false}
    }
  ],
  "query": "retry",
  "limit": 20,
  "before": 1797870200000,
  "ms": 900
}}
{"jsonrpc": "2.0", "id": 18, "result": {
  "sessions": [
    {
      "ref": {
        "program": "pi",
        "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
        "origin": {"config_dir": "/home/me/.pi-work", "cwd": "/home/me/app"},
        "records": {"file": "/home/me/.pi-work/sessions/app/afb561dc.jsonl"}
      },
      "title": "登录失败要重试",
      "updated": 1797870100000,
      "hits": [
        {"item": "u1", "role": "user", "text": "登录失败后 retry 2 次"},
        {"item": "a1", "role": "assistant", "text": "加好了：Retry 2 次，间隔 1 秒"}
      ],
      "more": 3
    }
  ],
  "until": 1797860000000
}}
```

- `ctxs` 是这家程序的几套配置：头一个是默认的，后面是各个预设的。几套可能存在同一处（目录联接），照真实的路径只搜一遍。
- 最近写的在前，一份一份往前看。找够 `limit` 个对话、过了 `ms` 毫秒就先回，`until` 写看到了哪：在这个时刻和之后写的都看过了。kuaid 接着要时带在 `before` 里，只要比它早的。全看完了不写 `until`。
- 每次至少看完一份；`updated` 一样的几份要么都看了，要么都没看。
- `hits` 的 `item` 是对话里那一条的编号（同 `records.read`），`role` 是 `user` 或 `assistant`，`text` 给命中处前后的一段，截短和标亮由 kuaid 做。最多给 20 条，`more` 写还有几条。
- 不要每份都解析：记录能有几个 GB。先在原文里照字节找，有的才解析。记录是一行一条 JSON 的，用 `jsonl.js` 的 [`search`](#用-jsonljs-读)：中文原样写的、写成 `\u4f60` 的都找得到。

### `oneshot`

问一句、答一句，不留下对话。写提交说明、整理记忆用它，用户没指定时由默认预设那家来答，它做不了的往后找。

```json
{"jsonrpc": "2.0", "id": 19, "method": "oneshot", "params": {
  "ctx": {
    "os": "linux", "home": "/home/me", "cwd": "/home/me/.kuai/run/ask", "program": "pi",
    "argv": ["pi"], "command": "pi", "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"}, "user": {"root": false}
  },
  "prompt": "Write the commit message for the changes below. …",
  "model": "openai/gpt-6-mini", "effort": "medium", "key": "9f2c…"
}}
{"jsonrpc": "2.0", "id": 19, "result": {"text": "登录失败时重试 2 次"}}
```

- 起一次程序的非交互模式，在 `ctx.cwd` 里（一个空目录）。会话不存盘，工具、MCP、扩展、钩子、说明文件都关掉：只要一段文字，别的只会变慢、多花额度，还可能动到正在用的 MCP 服务。
- 程序有常驻的后台服务的，问完不要把它带走：别的会话可能正用着。
- `prompt` 有几十 KB，从标准输入给：命令行里放不下，同一台主机上的别人也看得见。
- `model` 不写用程序自己的默认；写法同 `caps` 给的 `id`。
- `effort` 是 `caps` 里的一档思考深度，不写用低的；模型没有这一档的照程序的默认，不要报错。`tier` 是速度档，清单里有 `option:tier` 的才会给，不写用程序设置里的。
- 没登录回 `-32004`，用量到上限回 `-32015`，用户看到的话由 kuaid 写；别的错写程序的原话。
- 整理记忆一次要想几分钟，中间用 [`oneshot.output`](#oneshotoutput) 报着。

### `oneshot.output`

插件发的通知：`oneshot` 的答案又写出来一段，接在后面。整理记忆的进度照它画。

```json
{"jsonrpc": "2.0", "method": "oneshot.output", "params": {"key": "9f2c…", "text": "登录失败时"}}
```

- `key` 是 `oneshot` 给的，没给的不用报。
- kuaid 连着 5 分钟没听到就不等了。还在想、没写字的，每半分钟发一条 `text` 是空的。
- 攒一攒再发，一秒几条就够。最后以 `oneshot` 的回答为准。
- 程序中间看不出动静的，插件自己定一个总的时限，这阵替它报着。

### `handoff.path`

把对话转交给别家程序：回一个它打得开的文件，写进新对话的第一句话里。一个文件里有好几个对话的（数据库）另写 `conversation`。自己的格式别家看不懂的，先导出成一个文件再回它。

```json
{"jsonrpc": "2.0", "id": 16, "method": "handoff.path", "params": {
  "ref": {
    "program": "pi",
    "conversation": "afb561dc-d9ef-4424-a1a5-924cf671e2e7",
    "origin": {"cwd": "/home/me/app"},
    "records": {"file": "/home/me/.pi/agent/sessions/app/afb561dc.jsonl"}
  }
}}
{"jsonrpc": "2.0", "id": 16, "result": {"path": "/home/me/.pi/agent/sessions/app/afb561dc.jsonl"}}
```

### `service.sync`

后台服务由几个窗口共用的程序：服务不一定由 Kuai 启动，要它怎么样只能写进它自己的配置，以后谁启动都照着来。用户设了、改了、清了代理，或者预设用上了另一套配置，kuaid 就来说一遍。整份给，说几次结果都一样。

```json
{"jsonrpc": "2.0", "id": 17, "method": "service.sync", "params": {
  "places": [
    {"os": "linux", "home": "/home/me", "cwd": "", "program": "opencode", "argv": [], "user": {"root": false}},
    {"os": "linux", "home": "/home/me", "cwd": "", "program": "opencode", "argv": [], "env": {"XDG_CONFIG_HOME": "/home/me/work"}, "user": {"root": false}}
  ],
  "env": {"HTTP_PROXY": "http://127.0.0.1:7890", "HTTPS_PROXY": "http://127.0.0.1:7890", "NO_PROXY": "localhost,127.0.0.1,::1"}
}}
{"jsonrpc": "2.0", "id": 17, "result": {"services": [{"pid": 4242, "restart": ["service", "restart"]}]}}
```

- `places` 是用着的各套配置，`env` 里写着是哪一套。都用同一个默认端口的程序，不是默认的那几套各给一个空着的端口，已经写了的不动。
- `env` 是服务要带的代理变量，大小写照写；没设代理就是空的。以前写的换掉；代理清了、那一套不在 `places` 里了的去掉，盖掉的还原。
- 只动自己写的：写过什么、盖掉了什么记在数据目录里，值只记摘要，代理的地址里可能有密码。用户自己在那里写了代理的不动。
- `services` 是写过、去掉了的那几套现在在运行的服务。环境里的代理不对的由 kuaid 照它原来的程序和环境运行 `restart`，插件不要自己重启：插件起的进程会跟着插件一起结束。别的配置改了、要重新启动才生效的写 `"stale": true`；有会话在干活的写 `"busy": true`，kuaid 过一会儿再来。

### `config.resolve`

预设用的是哪一套配置：填了「配置目录」的在 `ctx.env` 里，没填的回默认的。读休眠、归档的对话和继续对话时先问它，回的 `origin`、`records` 放进 `ref`。只有一套配置的不用做，`origin` 里只有 `cwd`。

`ctx.argv` 是预设的命令拆成的参数。程序的参数能把记录换个地方放的，照它算出来写进 `records`（格式自己定），没换的不写。

```json
{"jsonrpc": "2.0", "id": 17, "method": "config.resolve", "params": {
  "ctx": {
    "os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi",
    "argv": ["pi", "--session-dir", "talks"], "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"}, "user": {"root": false}
  }
}}
{"jsonrpc": "2.0", "id": 17, "result": {
  "origin": {"config_dir": "/home/me/.pi-work", "cwd": "/home/me/app"},
  "records": {"dir": "/home/me/app/talks"}
}}
```

## 条目

`records.read` 的 `items` 照先后，一条一样东西。每条都有：

| | |
|---|---|
| `id` | 这个对话里唯一，重读还是它 |
| `rev` | 第几次改，从 1 起 |
| `turn` | 第几轮，从 1 起；0 是不属于哪一轮的 |
| `at`、`end` | 开始、结束的时刻（1970 年以来的毫秒数） |
| `status` | `running`、`done`、`failed`、`declined`（用户没批准）、`stopped`（用户停下了） |
| `kind` | 是什么，见下 |

一轮是用户说一句到程序做完：从 `user` 开始，末尾是一条 `turn`。记录里没有的自己补：少了它，派活的（`kuai session send … --wait`、定时任务）等不到结束，报「无法确认本轮是否已结束」。

| `kind` | 是什么 | 带什么 |
|---|---|---|
| `user` | 用户说的 | `text`，附的图 `images` |
| `assistant` | 程序说的，Markdown | `text` |
| `reasoning` | 思考，Markdown | `text`：直接显示，只有标题（整行加粗）的收成一行；写给模型自己看的写 `folded`，只显示「思考」，点开看全文 |
| `command` | 运行命令 | `command`、`output`；`cwd`、一句说明 `detail`、退出码 `exit`、放到后台的 `background` |
| `edit` | 改文件 | `files`；出错时程序说的 `output` |
| `tool` | 用别的工具 | `class`、工具名 `name`、对什么做 `target`、`output`；次要的参数 `detail`、参数原文 `input`、结果里的图 `images`、子任务做的事 `sub` |
| `todo` | 待办清单 | `todos`：`text` 和 `state`（`pending`、`active`、`done`、不用做了的 `skipped`、没做成的 `failed`）。干活时，这一轮最后那份显示在输入框上方 |
| `plan` | 提出的计划，Markdown | `text` |
| `sent` | 发给用户的文件 | `files`：绝对路径 `path`、字节数 `size`，直接显示的图片写 `image`（同 `images` 的一项）；说明 `text` |
| `noted` | 写入了一条项目记忆。由 Kuai 识别并改写，插件照常写 `tool`、`edit` | `name`、`about`、`project` |
| `notice` | 提示：换了模型、压缩了对话 | `text`；要人留意的 `warn`；自己写的提示另给一份英文 `text_en` |
| `error` | 出错 | `text` 是程序的原话；归得了类的写 `fail`；自己写的另给一份英文 `text_en` |
| `turn` | 一轮结束 | `ms` 用了多久（毫秒，不知道写 0），`stop` 怎么停的 |

```json RecItem
{"id": "u3", "rev": 1, "turn": 3, "at": 1797870300000, "status": "done", "kind": "user", "text": "照这张图改",
 "images": [{"id": "u3#0", "mime": "image/png", "name": "稿子.png"}]}
{"id": "e1", "rev": 2, "turn": 3, "at": 1797870310000, "end": 1797870311000, "status": "done", "kind": "edit", "files": [
  {"path": "src/login.ts", "op": "update", "added": 1, "removed": 1, "hunks": [
    {"old_start": 12, "new_start": 12, "lines": [" const user = find(name);", "-return user.id;", "+return user?.id;"]}
  ]},
  {"path": "src/user.ts", "op": "move", "to": "src/account.ts"}
]}
{"id": "r1", "rev": 1, "turn": 3, "at": 1797870312000, "end": 1797870312000, "status": "done",
 "kind": "tool", "class": "read", "name": "Read", "target": "src/login.ts", "detail": "1-80", "output": "import …"}
{"id": "s1", "rev": 5, "turn": 3, "at": 1797870313000, "status": "running",
 "kind": "tool", "class": "agent", "name": "Task", "target": "查登录页的调用方", "input": "{\"depth\": 2}", "output": "",
 "sub": {"id": "helper-1", "total": 7, "steps": [
   {"id": "s1.7", "turn": 3, "at": 1797870320000, "status": "running", "kind": "tool", "class": "search", "name": "Grep", "target": "login("}
 ]}}
{"id": "c3", "rev": 1, "turn": 3, "at": 1797870330000, "status": "running", "kind": "command",
 "command": "npm run dev", "cwd": "/home/me/app", "detail": "起开发服务器", "background": true}
{"id": "d1", "rev": 3, "turn": 3, "at": 1797870331000, "status": "done", "kind": "todo",
 "todos": [{"text": "改登录页", "state": "done"}, {"text": "补测试", "state": "active"}, {"text": "写说明", "state": "pending"}]}
{"id": "p1", "rev": 1, "turn": 3, "at": 1797870332000, "status": "done", "kind": "plan", "text": "1. 先改接口\n2. 再改页面"}
{"id": "n1", "rev": 1, "turn": 3, "at": 1797870333000, "status": "done", "kind": "notice", "text": "对话已压缩", "text_en": "Conversation compacted", "warn": false}
{"id": "x1", "rev": 1, "turn": 3, "at": 1797870334000, "status": "done", "kind": "error",
 "text": "You've hit your 5-hour limit", "fail": "limit", "limit": "5h", "resets": 1797886800, "retries": 2}
{"id": "t3", "rev": 1, "turn": 3, "at": 1797870334000, "end": 1797870334000, "status": "done", "kind": "turn", "ms": 34000, "stop": "limit"}
```

- 人自己在程序里运行的命令（`!npm test`）写两条：`user` 照敲的写，带感叹号；接着是 `command`。程序不接着答的，有了输出就写 `turn`。
- `edit` 的 `op`：`add`、`update`、`delete`、`move`（改到哪写 `to`）。`hunks` 每行开头是 `+`、`-` 或空格；行号不知道写 0，几行对比给不出就空着。
- `tool` 的 `class`：`read` 读文件、`list` 列目录、`search` 搜内容、`web` 搜网页、`fetch` 打开网页、`agent` 子任务、`mcp`、`other`。
- `sub`：子任务一共用了几次工具，最近的若干步；`id` 是它的编号，带着它能看整段对话（`records.read` 的 `sub`），看不了的不写。每步是一条，只写画一行要的；它最后答的放 `output`。
- `error` 的 `fail`：`overloaded` 服务器过载、`rate_limited` 请求太频繁、`server` 服务器出错、`network` 网络断了、`auth` 登录失效、`context_full` 上下文满了、`limit` 额度用完（另写是哪一项 `limit`、什么时候重置 `resets`，这一处是秒）、`compaction` 压缩失败、`refused` 被拒绝、`execution` 程序自己出错、`other`。程序重试过几次写 `retries`。各端照它写提示、给按钮。
- `turn` 的 `stop`：`done`（不写就是它）、`interrupted` 用户打断、`limit` 额度用完、`auth` 没登录、`error`。后三样都显示「失败」，原因在前面另写一条 `error`。
- 干活途中说给用户听的写 `assistant`，程序记在思考里的也是。
- 图只写编号和格式，要看时来取（`records.image`）。工具读到的、截的、生成的都给，对话里直接摆出来。

## 用 jsonl.js 读

[`jsonl.js`](../sdk/jsonl.js) 替你做 `records.read`：从上次读到的地方接着读、攒成条目、数修订号、翻页，文件被重写、换掉、删掉都认得，运行中的顺便盯着。`sessions.search` 也有现成的。和 `kuai.js` 一起拷进插件目录，也不要改。

下面是一个完整的插件：这家程序一个对话一个文件 `~/.aide/<会话号>.jsonl`，一行是一条 `{"id", "role", "text", "time"}`。

```toml
[program]
id = "aide"
name = "Aide"
bins = ["aide"]

[agent]
for = "aide"

[[agent.group]]
id = "session"
features = [{ id = "locate" }, { id = "records" }, { id = "sessions.search" }, { id = "oneshot" }]
```

```js main.js
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { Books, search, unwatch } = require("./jsonl.js");
const { codes, fail, run, serve } = require("./kuai.js");

const dir = path.join(os.homedir(), ".aide");
const fileOf = (conversation) => path.join(dir, `${conversation}.jsonl`);

/** 各个终端里的这一次运行：session → {run, started, file} */
const runs = new Map();

function running(at) {
  const found = runs.get(at.session);
  if (found?.run !== at.run) throw fail("没有这个会话", { code: codes.STALE, en: "No such session" });
  return found;
}

// 每份文件从头读时叫一次，回的 add 一行收一条
const reader = (items) => {
  let turn = 0;
  let asked = 0;
  items.info = { turn };
  return {
    add({ id, role, text, time }) {
      if (role === "user") {
        turn += 1;
        asked = time;
        items.info = { turn };
      }
      items.open = role === "user";
      items.put({ id, turn, at: time, status: "done", kind: role, text });
      // 这一轮做完了
      if (role === "assistant") items.put({ id: `${id}.end`, turn, at: time, end: time, status: "done", kind: "turn", ms: time - asked, stop: "done" });
    },
  };
};
const books = new Books(reader);

serve(
  {
    "session.open"({ at, started }) {
      if (!(runs.get(at.session)?.run > at.run)) runs.set(at.session, { run: at.run, started, file: "" });
      return {};
    },

    // 程序起来以后建的那个文件
    locate({ at }) {
      const run = running(at);
      const names = fs.existsSync(dir) ? fs.readdirSync(dir) : [];
      const born = names.filter((name) => fs.statSync(path.join(dir, name)).birthtimeMs >= run.started);
      if (born.length === 0) return { state: "pending" };
      const conversation = path.basename(born[0], ".jsonl");
      run.file = fileOf(conversation);
      return { state: "bound", conversation, records: {}, sure: born.length === 1 };
    },

    // 第一个参数是哪个文件，还没有的给空的
    "records.read": (ask) => books.read(ask.at ? running(ask.at).file : fileOf(ask.ref.conversation), ask),

    // 只有一套配置，不看 ask.ctxs
    "sessions.search"(ask) {
      const names = fs.existsSync(dir) ? fs.readdirSync(dir) : [];
      const files = names.map((name) => ({ id: path.basename(name, ".jsonl"), file: path.join(dir, name), updated: Math.round(fs.statSync(path.join(dir, name)).mtimeMs) }));
      return search(ask, files, reader, ({ id }) => ({ ref: { program: ask.ctxs[0].program, conversation: id }, title: id }));
    },

    async oneshot({ ctx, prompt, model, effort }, { signal }) {
      const args = ["--print", "--no-session", "--no-tools", "--effort", effort || "low", ...(model ? ["--model", model] : [])];
      const { code, stdout, stderr } = await run("aide", args, { signal, timeout: 290_000, cwd: ctx.cwd, input: prompt });
      if (code !== 0) throw fail(stderr.trim(), { code: /not logged in/i.test(stderr) ? codes.LOGIN : codes.OTHER });
      return { text: stdout.trim() };
    },
  },
  {
    on: {
      "session.close"({ at }) {
        if (runs.get(at.session)?.run !== at.run) return;
        runs.delete(at.session);
        unwatch(at.session);
      },
    },
  },
);
```

- `new Books(reader)`：`reader(items, file)` 造一个从头读的，回 `{add, pick, end}`。`file` 是哪份文件：子任务的记录另放一个文件时，照它找。
  - `add(entry)` 收一条。回 `false` 是接不上（程序退回前面另起了一支），会从头再读一遍。
  - `pick(entries)` 可以不写：从头读时先问它哪几条算数、照什么先后。
  - `end(stopped)` 可以不写：每次读到末尾叫它。程序出了错会自己再试的，那条错先留着：后面写了别的就不要了，`stopped`（程序停着，不会接着写了）是真的再放进去。
- `items.put(item)`：放一条，写成「[条目](#条目)」那样，`rev` 不用写。编号没见过的接在最后，见过的换掉原来那条。
- `items.get(id)`：现在的那一条，要改它就展开了再 `put`：`items.put({ ...items.get(id), output, status: "done" })`。
- `items.info` 是对话的情况，改了就整个换；`items.open` 是最后一轮还没写完。
- `books.read(file, ask, stopped)`：就是 `records.read` 的回答。`stopped` 可以不写，没在跑的算停着；在跑的，画面上看到停在输入框上有一会儿了（自己的 `view` 里记下）给 `true`。
- `unwatch(session)`：不再盯这个会话的文件。
- `search(ask, files, reader, about)`：就是 `sessions.search` 的回答。`files` 是各份记录，每个有 `file` 和 `updated`；`about(one)` 给有命中的那份的 `{ref, title}`，不算数的回空的。
- `peek(file, bytes, {end, only})`：只看文件的开头，`end: true` 看末尾；`only(行)` 回假的不解析。找标题、认是不是这个目录的对话用它。
- `entries(file, only)`：从头一条条给，`for await` 着用，够了就 `break`。找一张图用它。

## 时限和出错

- `locate`、`records.read`、`session.open` 10 秒，第一次读（`open`）60 秒，`caps` 100 秒，`oneshot` 5 分钟没报 `oneshot.output`，别的 60 秒。
- `locate`、`records.read` 问得勤，问一次不要整份重读：记着读到哪了，从那里往后读。
- 没做的方法回 `-32601`（SDK 替你回），这个版本做不了的回 `-32001`：都当没有这个功能。
- `launch`、`resume` 报错的 `message` 直接给用户看。
- 一个会话里出错只影响它自己。插件退出了 kuaid 会再起，正在跑的会话重新 `session.open`。

## 调试

```sh
kuai plugin call . session.open '{"at": {"session": "t1", "run": 1, "bind": 1, "serve": 1}, "group": "session", "ctx": {"os": "linux", "home": "/home/me"}, "pid": 1, "started": 0}' locate '{"at": {"session": "t1", "run": 1, "bind": 1, "serve": 1}}'
kuai plugin dev .
kuai session new -- pi                          # 开个终端起这家程序
kuai plugin log pi-agent -f                     # 问了什么、回了什么
kuai api talk.inspect '{}'                      # 各个终端认成了什么：连着哪个对话、读到几条、谁在做
kuai session capture t12                        # 对话读出来是什么样
kuai models pi                         # caps
kuai session new --chat pi 跑一下测试     # launch
kuai api conversations.list '{"program": "pi", "cwd": "/home/me/app"}'
kuai session search retry --program pi --json
kuai plugin call . oneshot '{"ctx": {"os": "linux", "home": "/home/me", "cwd": "/tmp"}, "prompt": "只回答 OK"}'
kuai repo message --program pi         # 在有暂存改动的仓库里
```
