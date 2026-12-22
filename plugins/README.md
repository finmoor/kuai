# agent 实现（插件）

Kuai 的对话底下是终端里各家原生的 AI 程序。认会话、读记录、认画面、往终端里交字这些「每家不一样」的部分由 agent 实现来做：一个独立的进程，和 kuaid 之间只走一套消息。

`builtin/` 编进 kuaid，由它另起进程（`kuaid agent-impl <名字>`）：

- `claude`、`codex`、`opencode`：随 Kuai 提供的三家。
- `office`：Word、Excel、PowerPoint 文件的预览。不做哪家程序，只做「文件预览」（见下）。
- `notify`：通知渠道 Webhook、Telegram（见「发生的事」）。
- `triggers`：触发器「文件有改动」「远程仓库有新提交」（见「触发器」）。

`extra/` 是另装的，Node.js 写，不编进 kuaid：

- `pi`：[pi](https://pi.dev) 的实现。完整的参考：自己带程序的定义，启动、恢复、认会话、读记录、列对话、认画面都做了。
- `codebuddy`：[CodeBuddy Code](https://www.codebuddy.ai/cli) 的实现。程序在 Kuai 的程序表里，清单不带定义；确认框、换模型和思考深度的面板、权限模式都做了。
- `notebook`：预览 Jupyter 的 `.ipynb`。
- `ntfy`：通知渠道 ntfy。
- `disk-watch`：磁盘将满时通知（通知类型、订阅、常驻、设置）。
- `http-trigger`：触发器「收到 HTTP 请求」。
- `export-html`：把对话导出成一个网页文件。
- `permalink`：文件、仓库菜单里「复制网页链接」。
- `opencode-budget`：OpenCode 本月的花费占预算的百分之几（额度组）。

`sdk/kuai.js` 是写插件用的 SDK（一个文件，Node.js 18 以上），各个插件里各放一份。`kuai plugin new <目录>` 照 `sdk/template` 生成一个能运行的插件。

另装的插件和这三家走同一条路，任何语言都能写。

## 装、启用、选

```sh
kuai plugin check <目录>       # 不安装：查清单、起一次、握手
kuai plugin add <目录|git 地址>  # 装到 ~/.kuai/plugins/<名字>/，装上是「未确认」，不运行
kuai plugin enable <名字>      # 确认并启用
kuai plugin list              # 装着哪些
kuai plugin programs          # 各家程序的各组现在由谁做
kuai plugin use <程序> <插件|auto> [--group <组>]   # 指定由谁做
kuai plugin update|disable|remove <名字>     # remove --data：它保存的数据一起删
kuai plugin config <名字> [名称=值…]        # 看、填插件的设置
```

- 启用以后，插件的代码以你的身份在主机上运行。确认的是整个目录当时的内容：之后任何文件变了都要重新 `enable`，目录里有指到外面的链接的不给确认。
- 同一家程序的一个组有几个插件能做时，随 Kuai 提供的在前；要换成另装的，用 `kuai plugin use` 指定。
- 插件按主机装、按主机选。
- 界面上：「管理此主机」的「插件」页装、启用、更新、卸载，「AI 程序」页的「提供方」一列选由谁做（点开一行按组选）。手机在主机页的「插件」「AI 程序」里，只能按整家选。

## 写一个

```sh
kuai plugin new <目录>                    # 生成一个能运行的插件，名字取目录名
kuai plugin dev <目录>                    # 开发模式：直接运行这个目录里的代码，不用确认，文件改了自动重起
kuai plugin log <名字> -f                 # 看 kuaid 和它之间收发的每一行（→ 发给插件，← 插件发来，! 它的标准错误输出）
kuai plugin record <会话> <目录> <样本名>   # 把终端现在的一屏存成样本
kuai plugin check <目录>                  # 握手，拿每个样本的画面问一次 view，和样本里记的比
```

1. 清单里先只写程序的定义和 `session`、`screen` 两个组各一个功能点，`kuai plugin dev` 关联上。
2. 在 Kuai 的终端里起那个程序，`kuai plugin log -f` 里看得到 kuaid 问了什么、屏幕长什么样。
3. 一样一样做：`view`（认画面）→ `locate`（这次运行连着哪个对话）→ `records.read`（读记录）→ `launch`（启动的参数）。改了文件马上生效，会话不用重开。
4. 把各种画面开出来（空的输入框、有字、在干活、提问、菜单），各 `kuai plugin record` 一份。样本里的 `view` 是当时的识别结果：认错的改成对的再提交；公开前去掉画面里的路径、账号。
5. `kuai plugin check` 过了，`kuai plugin remove` 解除关联，照正常的装法装一遍试试。

开发模式的插件不经确认就运行，只给自己写的代码用；界面上它的状态写「开发模式」。

## 目录

```
plugin.toml        清单
main.js            代码（怎么起写在清单的 run）
samples/<版本>/     录下来的画面和当时的识别结果，kuai plugin check 用（可选）
```

样本是 `{ "about": "这一屏是什么情形", "screen": {…}, "view": {…} }`，`<版本>` 是程序的版本。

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
  { id = "option:effort", by = "default", cycle = "shift+tab" },
]

[program]                      # 程序表里没有的程序才写
id = "pi"                      # 编号是 <插件名>/<id>：pi-agent/pi
name = "pi"
bins = ["pi"]                  # 进程名、命令名
wait = 3                       # 静默几分钟算待查看
# 怎么按会话号继续（休眠后恢复、归档的「继续」）；没写的不能休眠、归档后不能继续
resume = { flag = "--session-id", drop = ["-c", "--continue"], drop_valued = ["--session"], last = "-c" }
# 「管理此主机 → AI 程序」页的安装、更新、登录
setup = { npm = "@earendil-works/pi-coding-agent", update = "pi update self" }
# 命令参数的写法：开成终端时选模型、用在定时任务里
args = { model = "--model", effort = "--thinking" }
```

- `for`：程序表里的编号（`claude`、`codex`、`opencode`、`agy`、`qwen`、`kimi`、`copilot`、`gemini`、`aider`、`codebuddy`、`cursor-agent`、`amp`、`goose`、`crush`、`droid`、`auggie`），或自己 `[program]` 里的 `id`。
- 功能点的 `by`：`plugin`（默认，插件自己做）、`default`（用 kuaid 的默认做法）、`none`。没列的、版本和系统不在范围里的都是不做，不落到默认。
- 程序升级改了画面或参数：旧的那一段区间收到新版本为止，另加一段从新版本起的。认不出程序版本时当成最新。
- `resume`：`flag`（命令后面加 `<flag> <会话号>`）和 `subcommand`（程序名后面加 `<subcommand> <会话号>`）写一个；`drop`、`drop_valued` 是平时的命令里要先去掉的「继续」参数（不带值的、带一个值的）；`last` 是继续上一次对话的参数。
- `args`：`model`、`effort` 是指定模型、思考深度的参数（`effort` 可以不写）；`prompt` 是第一条消息前面的参数，不写是跟在 `--` 后面，以等号结尾的（`--prompt=`）用等号连着；`read_only`、`accept_edits`、`auto`、`skip_all` 是定时任务「需要确认时」四种各加的参数，程序没有的不写。模型列表问插件的 `caps`。没写 `args` 的开成终端时不能选模型，也不能用在定时任务里。
- `setup`：`npm` 是 npm 上的包名（据此查最新的版本；没另写命令时照它安装、更新），`install`、`update`、`login` 是在终端里运行的命令。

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
- 出错时 `message` 是给人看的一句话；`data` 里可以带英文的 `{"en": "…"}`，界面是英文时显示它。
- 一个请求的时限：`view` 1 秒，`locate`、`records.read`、`session.open` 10 秒，`caps`、`quota` 100 秒，别的 60 秒。

各条消息带什么，以 [`crates/fr-plugin/src/proto.rs`](../crates/fr-plugin/src/proto.rs) 为准；清单的字段见 [`manifest.rs`](../crates/fr-plugin/src/manifest.rs)。真实的收发用 `kuai plugin log` 看。

### 几条主要的

会话级的请求都带 `at`：`{session（终端的编号）, run, bind, serve}`，原样当成这次运行的记号用。

`session.open`：一个终端里起了这家程序（会话组、画面组各来一次）。

```json
{"at": {"session": "t12", "run": 1, "bind": 1, "serve": 1}, "group": "session",
 "ctx": {"os": "linux", "home": "/home/me", "cwd": "/work/demo", "program": "pi-agent/pi"},
 "pid": 4242, "started": 1767225600000, "argv": ["pi", "--thinking", "low"]}
```

`locate` → 这次运行连着哪个对话。`records` 自己定，kuaid 原样存着；`sure` 是有没有把握没认反。

```json
{"state": "bound", "conversation": "0a1b…", "records": {"file": "/home/me/.pi/…jsonl"}, "by": "launch", "sure": true, "version": "1.2.0"}
```

还认不出回 `{"state": "pending"}`。

`records.read`：`mode` 是 `open`（最近的一段）、`tail`（上次以后新增和改了的，带着上次回的 `gen`、`tail`）、`before`（更早的一页，带 `head`）。回：

```json
{"state": "ok", "gen": "k3-1", "tail": "7:0", "head": "0", "more_before": false, "through": 2, "open_turn": false,
 "info": {"turn": 2, "model": "acme/big", "effort": "low"},
 "items": [
   {"id": "u1", "rev": 1, "turn": 1, "at": 1767225601000, "status": "done", "kind": "user", "text": "跑一下"},
   {"id": "a1.0", "rev": 1, "turn": 1, "at": 1767225602000, "status": "done", "kind": "reasoning", "text": "…"},
   {"id": "c1", "rev": 2, "call": "c1", "turn": 1, "at": 1767225602000, "end": 1767225603000, "status": "done",
    "kind": "command", "command": "echo hi", "output": "hi\n"},
   {"id": "a2.0", "rev": 1, "turn": 1, "at": 1767225604000, "status": "done", "kind": "assistant", "text": "好了"},
   {"id": "t1", "rev": 1, "turn": 1, "at": 1767225604000, "kind": "turn", "stop": "done", "ms": 3000}
 ]}
```

- 条目的 `kind`：`user`、`assistant`、`reasoning`、`command`、`edit`、`tool`（`class`：`read`、`list`、`search`、`web`、`fetch`、`agent`、`mcp`、`other`）、`todo`、`plan`、`notice`、`error`、`turn`（一轮结束，`stop`：`done`、`interrupted`、`limit`、`auth`、`error`）。
- `user`（附的图）、`tool`（结果里的图：读了一张图片、截的屏）可带 `images`：`[{"id", "mime", "name"}]`，各端要看时用 `records.image` 照 `id` 取。
- 起子任务的调用（`class` 是 `agent`）可带 `sub`：`{"total": 一共几步, "steps": [最近的若干步]}`，每步是一条只带画一行要的条目（不带参数、对比和输出）；子任务最后答的放 `output`。
- 一条改了（调用有了结果）就把 `rev` 加一再给一次；`status` 是 `running`、`done`、`failed`、`declined`、`stopped`。
- 回答里带 `"watched": true`：插件自己盯着这份记录，变了会发通知 `records.dirty`（`{"at": …}`，照 `records.read` 问来的那个 `at`），kuaid 马上来读，平时就问得慢（干活时 3 秒、闲着 30 秒一次）。没带的照旧 1 秒、3 秒问一次。
- `gen` 是这份记录的代次：记录被重写、回到前面另起一支时换一个，kuaid 看到对不上会重新 `open`。

`view`：一屏字 → 现在是哪种界面。`screen.lines[].text` 是各行的字，`faint` 是行尾几个字是淡色的。回：

```json
{"noise": [[0, 25], [28, 29]], "screen": "input", "busy": "no", "can_send": true,
 "draft": {"state": "empty"}, "ask": {"state": "none"}, "status": {"state": "present", "effort": "low"}}
```

- `screen`：`starting`、`input`（输入框）、`ask`（提问）、`terminal`（要到终端操作）、`unknown`。
- `noise`：可以随便变的行（`[从, 到]`）；别的行变了 kuaid 就再问一次。
- `draft`：输入框里的字，`state` 是 `empty`、`text`（带 `text`）、`folded`（程序把贴进去的折成了一行摘要）、`partial`、`unknown`。
- `ask`：程序在问（确认框、菜单）。`state` 是 `present` 时带 `mark`（按内容算的记号，换了一个提问就变）、`kind`、`title`、`detail`、`choices`（`id`、`kind`、`label`，按哪个 `key` 选它，指着的那项 `selected`，后面写的说明 `hint`，现在用着的 `current`、`label` 里去掉打的勾、`(current)`）。选项没有自己的键时给 `nav`（`prev`、`next`、`confirm`），用默认做法回答（`act.answer`）时 kuaid 挪到那一项再确认。`kind` 是 `dialog` 的只出一个「关掉」，请人到终端操作；同时带着 `panel` 的，kuaid 把面板的各项出成选项。
  - `kind` 是 `question`（程序问人，几选一或多选）：`title` 是问的话，`detail` 是短标题；选项的 `kind` 写 `other`（说明放 `hint`，勾上的 `checked`），能自己写的那一项写 `text`（`label` 是已经写的字），多选的「交」写 `submit`；`nav` 多一个 `toggle`（勾选的键）。几题分几页的一页一个提问；最后问交不交的那页用 `menu`，都答了时「交」的 `kind` 写 `submit`，kuaid 替人按。
  - `kind` 是 `plan`（确认计划）：`body` 是屏幕上的计划，全文另存成文件的把路径写进 `file`；能写修改意见的那一项写 `text`。
  - 提问比屏幕高、顶上滚出去了：`above` 写滚出去几行，kuaid 把它们放进 `screen.over` 马上再问一次；带 `kept` 的是 kuaid 早先记下、已经核对过接得上的，不用再对行数。补不全的写 `dialog`。
- 运行中换模型、思考深度、权限模式用默认做法（`option:*` 的 `by = "default"`）有两种写法：
  - `cycle = "<键>"`：kuaid 按这个键，按到 `status` 里的 `model`、`effort`、`mode` 是要的那个为止，转了一圈没有就报没有这一项。
  - `open = "<命令>"`：kuaid 输入这句、回车打开面板，照 `panel` 挪到要的那一项再按 `apply`。面板开着时 `view` 里带 `panel`：`{"id": "model", "options": [{"id": "acme/big", "pointed": true}, …], "prev": "up", "next": "down", "apply": "enter"}`，`id` 和 `caps` 里报的一样；选项可带 `hint`、`current`（同 `choices`，对话里列出来时写）。先开出来的是别的面板（先选范围、先选模型）时在清单里写 `via = ["<那个面板的 id>"]`，kuaid 按它的 `apply` 走过去；同一屏上还能调别的选项（选模型的面板里左右键调思考深度）的放在 `panels` 里。
- `rebind`：屏幕上看得出换了对话（程序里新开、恢复了别的）。kuaid 马上再问一次 `locate`。
- 用默认做法发话（`act.send` 的 `by = "default"`）要认得出：`screen` 是 `input`、`can_send`、`ask.state` 是 `none`，`draft` 认得出是空的还是那句话。kuaid 先清掉框里没发的字（清单里的 `clear` 键，按一次清一行；清一行要按几个键的用空格隔开，如 `ctrl+u backspace`），贴进去，等 `draft` 就是这句话再回车。

`launch`、`resume` → 启动的参数表（不是一行命令，怎么加引号是 kuaid 的事）：

```json
{"argv": ["pi", "--session-id", "0a1b…", "--model", "acme/big"],
 "with_prompt": {"argv": ["pi", "--session-id", "0a1b…", "--model", "acme/big", "--", "{prompt}"]},
 "conversation": "0a1b…", "stays": true, "ready_ms": 60000, "refused": [{"option": "mode", "why": "…"}]}
```

## 文件预览

不能直接显示的文件由插件转成能画的东西，画是各端的事。清单里写能转哪些扩展名（不写 `[agent]` 也行）：

```toml
[[preview]]
name = "Excel"
extensions = ["xlsx", "xlsm"]
```

kuaid 收到 `fs.preview` 时照扩展名找插件（随 Kuai 提供的在前，另装的照装的先后），发 `preview.open`：

```json
{"path": "/home/me/报价.xlsx", "limit": 2097152, "purpose": "view"}
```

- `limit`：内容最多给这么多字节，超了截掉并回 `cut: true`。
- `purpose`：`view` 给人看；`agent` 给 AI 程序读，`limit` 小些，尽量给纯文字。

回一份预览，`format` 四选一：

```json
{"format": "markdown", "text": "# 标题\n\n正文"}
{"format": "sheets", "sheets": [{"name": "订单", "rows": [["名称", "数量"], ["螺丝", "300"]], "more": 3000}]}
```

- `text`：纯文字。`markdown`：Markdown。`html`：一份不联网、不跑脚本也能看的网页（各端放在隔离的框里画）。这三种内容都在 `text`。
- `sheets`：表格，一张表一行行的格子，每格是显示的字。
- 没给全的写明，各端照着告诉用户：`cut: true`；表格另写每张表的 `more`（后面没给的行数）、`more_cols`（右边没给的列数）和整份的 `more_sheets`（后面没给的工作表）；一页一页的写 `pages`、`pages_shown`。
- `plain: true`：只带了文字和表格，样式、图片没带。
- 报错：文件坏了或不是这种格式回 `-32009`，太大不转回 `-32010`，加了密的回 `-32011`，别的照常。时限 60 秒。

命令行：`kuai fs preview <路径>`（`--agent` 照给 AI 程序读的长度，`--json` 原样输出）。

## 设置

要人填的几样写在清单里，各端照着画表单，kuaid 存值（密码类的只有自己能读，存下后不再给各端）：

```toml
[[setting]]
id = "token"          # 字母、数字、-、_
label = "令牌"
label_en = "Token"    # 可不写
kind = "secret"       # text（默认）、secret、bool、choice、number
required = true
hint = "在后台的「接口」页生成"   # 框下面的一句说明；英文的写 hint_en
# default = "origin"      没填时插件用的值，写在空框里；bool、choice 直接是它（secret 不能写）
# example = "https://…"   空框里的示例
# choice 的另写 options = ["a", "b"]，给人看的名字写 option_names = ["甲", "乙"]（英文 option_names_en）
```

握手时带在 `initialize` 的 `settings` 里（`{"token": "…"}`）。用户改了设置，kuaid 结束这个进程，下次用到照新的起。

通知渠道每个去处要填的（`[[notify.field]]`）是同一种写法。

## 发生的事

会话等人回答、一轮做完、定时任务跑完或运行不了时，kuaid 记一件事。内置的类型：`ask`、`done`、`task_done`、`task_failed`；插件可以另加（见「通知类型」）。

```json
{"seq": 12, "kind": "ask", "at": 1797870190856, "host": "dev-server",
 "session": {"id": "t12", "name": "修登录", "program": "claude", "cwd": "/home/me/app"},
 "task": {"id": "k3", "name": "每日巡检", "run": "r41"},
 "title": "修登录：等待确认", "text": "运行 npm test"}
```

- `seq` 在这台主机上从 1 起、不重复。`session`、`task` 有哪个带哪个。`title`、`text` 是给人看的两行。
- 一轮做了不到 20 秒的不记「做完」；kuaid 起来时就挂着的提问不再记一次。

**订阅**：清单里写要哪几类，发生了 kuaid 发 `events.push`：

```toml
[events]
subscribe = ["ask", "task_failed"]
```

```json
{"events": [{"seq": 12, "kind": "ask", …}]}
```

别的插件的类型写 `插件名/编号`；自己报的不能自己订。

回了（`{}`）才算收到；没回的、插件没起着时的，kuaid 攒着（每个插件最多 200 件），下次连同新的照先后再发。

**通知渠道**：把一件事发到外面。清单里声明，用户在主机上加「通知渠道」、填地址和令牌、选要哪几类（`kuai notify add`）：

```toml
[[notify]]
id = "file"
name = "写入文件"
name_en = "Append to file"

[[notify.field]]
id = "path"
label = "文件路径"
required = true
```

kuaid 发 `notify.send`，`values` 是那个去处填的，`title`、`text` 已照它的语言写好：

```json
{"channel": "file", "values": {"path": "/home/me/notes.log"}, "notice": {…}}
```

发出去了回 `{}`；报错的 kuaid 隔 10 秒、60 秒再试两次，界面上显示最近一次的原因。时限 30 秒。

**通知类型**：插件自己报的一类事。清单里声明，用户在通知渠道里和内置的几类一起勾：

```toml
[[notice]]
id = "low"            # 别处写成 disk-watch/low（插件名/编号）
name = "磁盘将满"
name_en = "Disk almost full"
default = true        # 新加的通知渠道默认勾上；只给要人处理的写，默认不勾
```

发生了用 `host.notice` 报（见「插件问 kuaid」），kuaid 发给勾了它的渠道、订了它的插件。`kuai notify kinds` 列出现有的类型。

**一直跑着**：清单写 `resident = true` 的，kuaid 起来就起它，没人用也不结束，退出了 5 分钟后再起。要自己盯着什么（文件、端口）的插件用；启用时会告诉用户。只订阅、只做渠道的不用写：有事时 kuaid 会起它。

## 触发器

定时任务除了按时间，还能由插件叫起来运行。清单里声明一种触发器和每个任务要填的：

```toml
[[trigger]]
id = "file"
name = "文件有改动"
name_en = "File changes"

[[trigger.field]]
id = "path"
label = "文件或目录"
required = true
```

任务挂上以后（`kuai task add … --on file --with path=/srv/app`），kuaid 发 `trigger.watch`，`key` 是它起的、这个插件里唯一：

```json
{"key": "task1797871210983", "trigger": "file", "params": {"path": "/srv/app"}}
```

- 盯不了（路径不存在、参数不对）就报错，kuaid 记下原因，每 10 秒再交一次。
- 同一个 `key` 再来一次是换参数；`trigger.unwatch {"key": …}` 是不盯了。
- 插件重起以后 kuaid 把在用的重发一遍，插件自己不用存。有任务挂着时 kuaid 不因为闲着结束它。

该运行时发通知（不带 `id`）：

```json
{"jsonrpc": "2.0", "method": "trigger.fired", "params": {"key": "task1797871210983", "summary": "src/main.rs (+2)"}}
```

`summary` 是一句原因，记进那次运行。kuaid 照「上次运行尚未结束时」的规矩起一次；同一个任务 5 秒以内再叫的不理。连着叫的（一直在改的文件）由插件自己攒一攒再报。任务自己会改被盯的目录时，「上次运行尚未结束时」要选跳过，不然会自己叫自己。

## 插件问 kuaid

插件也能发请求给 kuaid（带 `id`，方法以 `host.` 开头），一秒内有回答：

| 方法 | 参数 | 回答 |
|---|---|---|
| `host.sessions` | 无 | `{"sessions": [{"id": "t12", "name": "修登录", "cwd": "…", "program": "claude", "status": "running"}]}`；不是 AI 程序的 `program` 是空的、`status` 是 `null` |
| `host.notice` | `kind`、`title`、`text` | `{}`。报一件事，`kind` 是清单 `[[notice]]` 的编号，没声明的回 `-32602`；同一类两秒内再报的回 `-32006` |

另有两个通知（不带 `id`）：`host.log {"level", "text"}` 写进 kuaid 的日志，`trigger.fired` 见「触发器」。

## 命令

插件可以往会话、文件、仓库的菜单里加命令：

```toml
[[command]]
id = "copy-dir"
name = "复制会话目录"
name_en = "Copy session directory"
where = ["session"]        # session、file、repo
```

点了以后 kuaid 发 `command.run`：

```json
{"command": "copy-dir", "target": {"kind": "session", "session": "t12", "name": "修登录", "program": "claude", "path": "/home/me/app"}}
```

`file`、`repo` 的 `target` 只有 `kind` 和 `path`。回的三样都可以没有：

```json
{"message": "修登录：/home/me/app", "url": "https://…", "copy": "/home/me/app"}
```

`message` 是给人看的一句；`url`（只认 http、https）由发起的那一端打开；`copy` 由那一端复制。命令行：`kuai plugin commands`、`kuai plugin run <插件名>/<命令> --session t12`（命令行里只把这三样写出来，不替人打开、复制）。时限 60 秒。

## 导出对话

对话能导出成一个文件。Markdown 是 Kuai 自己写的；别的格式由插件做：

```toml
[[export]]
id = "json"
name = "JSON"
extension = "json"
```

`kuai session export <会话> --format <插件名>/json` 时 kuaid 读出整段对话，发 `export.render`：

```json
{"format": "json",
 "meta": {"title": "修登录", "program": "Claude Code", "model": "…", "cwd": "/home/me/app", "host": "dev-server", "when": "2026-12-22 10:30"},
 "items": [{"id": "…", "turn": 1, "kind": "user", "text": "修一下登录"}, …]}
```

回 `{"text": "…"}`；可以带 `name`（建议的文件名），不带由 kuaid 照标题和扩展名起。`items` 是上层协议的条目（`fr_core::agent::Item`）。时限 60 秒。

## 用 Rust 写

依赖本仓库的 `fr-plugin`（git 依赖），实现 `fr_plugin::serve::Agent`（没实现的方法默认回「不支持」），`main` 里调 `fr_plugin::serve::serve`。三家官方实现都是这样写的。
