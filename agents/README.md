# agent 实现（插件）

Kuai 的对话底下是终端里各家原生的 AI 程序。认会话、读记录、认画面、往终端里交字这些「每家不一样」的部分由 agent 实现来做：一个独立的进程，和 kuaid 之间只走一套消息。

- `claude`、`codex`、`opencode`：随 Kuai 提供的三家，编进 kuaid，由它另起进程（`kuaid agent-impl <名字>`）。
- `example-node`：最小的示例，Node.js 写的，照它改。

另装的插件和这三家走同一条路，任何语言都能写。

## 装、启用、选

```sh
kuai plugin check <目录>       # 不安装：查清单、起一次、握手
kuai plugin add <目录|git 地址>  # 装到 ~/.kuai/plugins/<名字>/，装上是「未确认」，不运行
kuai plugin enable <名字>      # 确认并启用
kuai plugin list              # 装着哪些
kuai plugin programs          # 各家程序的各组现在由谁做
kuai plugin use <程序> <插件|auto> [--group <组>]   # 指定由谁做
kuai plugin update|disable|remove <名字>
```

- 启用以后，插件的代码以你的身份在主机上运行。确认的是整个目录当时的内容：之后任何文件变了都要重新 `enable`，目录里有指到外面的链接的不给确认。
- 同一家程序的一个组有几个插件能做时，随 Kuai 提供的在前；要换成另装的，用 `kuai plugin use` 指定。
- 插件按主机装、按主机选。
- 界面上：「管理此主机」的「插件」页装、启用、更新、卸载，「AI 程序」页的「提供方」一列选由谁做（点开一行按组选）。手机在主机页的「插件」「AI 程序」里，只能按整家选。

## 目录

```
plugin.toml        清单
main.js            代码（怎么起写在清单的 run）
samples/<版本>/     录下来的真实画面和记录，测试用（可选）
```

## 清单 `plugin.toml`

```toml
protocol = 4
name = "pi-agent"              # 小写字母、数字、-、_
version = "0.1.0"
run = ["node", "main.js"]      # 在插件目录里起；第一个词是目录里的文件就用它，不是的照 PATH 找
needs = "Node.js 18 以上"       # 起不来时提示用

[agent]
for = "pi"                     # 做哪家程序

[[agent.group]]                # 做哪几个组，可以只做一个
id = "screen"
ranges = [{ since = "1.2.0" }] # 能用的程序版本，[since, until)，两头都可以不写
os = ["linux", "macos", "windows"]
features = [                   # 组里的功能点；没列的就是不做
  { id = "view" },
  { id = "act.send", by = "default", clear = "ctrl+u" },
  { id = "act.interrupt", by = "default", keys = ["esc"] },
  { id = "option:model", by = "default", open = "/model" },
]

[program]                      # 程序表里没有的程序才写
id = "pi"                      # 编号是 <插件名>/<id>：pi-agent/pi
name = "pi"
bins = ["pi"]                  # 进程名、命令名
wait = 3                       # 静默几分钟算待查看
```

- `for`：程序表里的编号（`claude`、`codex`、`opencode`、`agy`、`qwen`、`kimi`、`copilot`、`gemini`、`aider`、`codebuddy`、`cursor-agent`、`amp`、`goose`、`crush`、`droid`、`auggie`），或自己 `[program]` 里的 `id`。
- 功能点的 `by`：`plugin`（默认，插件自己做）、`default`（用 kuaid 的默认做法）、`none`。没列的、版本和系统不在范围里的都是不做，不落到默认。
- 程序升级改了画面或参数：旧的那一段区间收到新版本为止，另加一段从新版本起的。认不出程序版本时当成最新。

## 四个组

一个组只由一个插件做，一个插件可以只做其中几组。

| 组 | 功能点 |
|---|---|
| `session` 会话 | `launch`、`resume`（启动、恢复的参数）；`locate`、`locate.quick`（这次运行连着哪个对话）；`records`（读对话记录）；`records.image`；`sessions.list`（列出目录下的对话）；`handoff.path`（转交时记录在哪）；`caps`（能选的模型、思考深度、权限模式、命令） |
| `screen` 画面和操作 | `view`（一屏字是哪种界面：输入框、提问、要到终端操作）；`act.send`、`act.interrupt`、`act.answer`（发话、打断、回答）；`option:model`、`option:effort`、`option:mode`（运行中改） |
| `quota` 额度 | `quota` |
| `links` 路径和网址 | `links`（还没接） |

有插件做 `session` 组的程序才能开成对话；别的只在终端里用。

## 消息

- 标准输入输出上一行一条 JSON（UTF-8），JSON-RPC 2.0，双向。标准错误输出进 kuaid 的日志。
- 用到才起，没人用 10 分钟后结束。环境变量 `KUAI_PLUGIN_DIR` 是插件的目录，`KUAI_PLUGIN_DATA` 是给它放数据的目录。
- 握手：kuaid 发 `initialize {protocol, kuaid, os}`，回 `{protocol, lanes: {watch, act}, screen: {styles}}`。`protocol` 对不上就不用它。
- 心跳：kuaid 每 10 秒发通知 `ping {n}`，回通知 `pong {n}`；连着三次没回算没了。
- kuaid 问的方法名不带前缀：`session.open`、`locate`、`records.read`、`view`、`launch`……；通知有 `session.close`、`bind.set`、`session.title`。插件发给 kuaid 的以 `host.` 开头（`host.log`），另有 `records.dirty`。
- 不认得的字段忽略，不认得的方法回 `-32601`，这个版本做不了的回 `-32001`。
- 一个请求的时限：`view` 1 秒，`locate`、`records.read`、`session.open` 10 秒，`caps`、`quota` 100 秒，别的 60 秒。

各条消息带什么，以 [`crates/fr-plugin/src/proto.rs`](../crates/fr-plugin/src/proto.rs) 为准；清单的字段见 [`manifest.rs`](../crates/fr-plugin/src/manifest.rs)。

## 用 Rust 写

依赖本仓库的 `fr-plugin`（git 依赖），实现 `fr_plugin::serve::Agent`（没实现的方法默认回「不支持」），`main` 里调 `fr_plugin::serve::serve`。三家官方实现都是这样写的。
