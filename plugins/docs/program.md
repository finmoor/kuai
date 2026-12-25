# AI 程序

让 Kuai 认得一家 AI 程序，或替它做「认会话、读记录、认画面」这些每家不一样的事。Kuai 的对话底下就是终端里各家原生的程序，和它们打交道的部分都由插件来做：随 Kuai 提供的几家和另装的走同一条路。

分三组，一个组只由一个插件做，一个插件可以只做其中几组：

| 组 | 做什么 |
|---|---|
| [`session`](session.md) | 怎么启动、恢复，这次运行连着哪个对话，读对话的记录，能选什么 |
| [`screen`](screen.md) | 认画面，发话、打断、回答、换模型 |
| [`quota`](quota.md) | 额度用了多少 |

做了 `session` 的才能开成对话，别的只在终端里用。

外挂插件：[`pi-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/pi-agent)（Kuai 不认得的程序：自己带定义）、[`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)（程序表里有的：只写做哪家）。

## 清单

Kuai 认得的程序，写它的编号就行：`claude`、`codex`、`opencode`、`agy`、`qwen`、`codebuddy`、`kimi`、`copilot`、`gemini`、`aider`、`cursor-agent`、`amp`、`goose`、`crush`、`droid`、`auggie`。

```toml
[agent]
for = "codebuddy"

[[agent.group]]
id = "session"
ranges = [{ since = "2.180.0", until = "3.0.0" }, { since = "3.1.0" }]
os = ["linux", "macos", "windows"]
features = [
  { id = "locate" },
  { id = "records" },
  { id = "caps", ranges = [{ since = "2.191.0" }] },
]

[[agent.group]]
id = "screen"
features = [
  { id = "view" },
  { id = "act.send", by = "default", clear = "ctrl+k backspace ctrl+u backspace delete" },
  { id = "act.interrupt", by = "none" },
]
```

- `ranges`：能用的程序版本，`[since, until)`，两头都可以不写；几段不能重叠。组上写了，功能点上还能再收窄。程序的版本照 `locate` 回的 `version`，还不知道时当成最新的。
- `os`：能用的系统，不写是都能用。
- `by`：`plugin` 插件自己做（不写就是它）；`default` 用 kuaid 的默认做法，只有 `screen` 组的动作有；`none` 不做。
- 没列的、版本和系统不在范围里的都是不做，不会落到默认做法。

程序升级改了画面、参数时：旧的那一段收到新版本为止，另加一段从新版本起的，或把新的单做一个插件。

Kuai 不认得的程序，另写 `[program]`，`for` 写它的 `id`：

```toml
[program]
id = "pi"                      # 小写字母、数字、-、_。全名是 <插件名>/<id>：pi-agent/pi
name = "pi"                    # 给人看的
bins = ["pi"]                  # 进程名、命令名：照它认出终端里跑着这家程序。别家已经用着的名字不算
wait = 3                       # 静默几分钟算待查看；不写照默认
newline = "alt+enter"          # 只给 Windows 上收不到粘贴标记、一个键一个键读字的程序写（用 ReadConsoleInput 读的，
                               # 如 Codex）：几行的话贴进去时，行与行之间改按这个键。平常的程序不写
attach = true                  # 单独贴进去的一个图片路径，它换成附件。不写的，对话里附的图把路径接在话后面

# 怎么按会话号继续：休眠后恢复、归档的「继续」。不写的不能休眠、归档以后不能继续
[program.resume]
flag = "--session-id"          # 命令后面加 <flag> <会话号>
drop = ["-c", "--continue"]    # 平时的命令里要先去掉的「继续」参数：不带值的
drop_valued = ["--session"]    # 带一个值的
last = "-c"                    # 继续上一次对话的参数

# 「管理此主机」的「AI 程序」页怎么安装、更新、登录：在终端里运行的命令
[program.setup]
npm = "@earendil-works/pi-coding-agent"   # npm 上的包名：查最新的版本；没写 install、update 的照它安装、更新
update = "pi update self"
login = "pi login"

# 命令参数的写法：开成终端时选模型、用在定时任务里。不写的两样都没有。有哪些模型问 caps
[program.args]
model = "--model"
effort = "--thinking"

# 配置目录：写了的，预设里能填「配置目录」（另一套设置、另一个账号），额度也照它分账号。插件从 ctx.env 拿到它，
# 要做 config.resolve（见 session.md）
[program.config]
env = "PI_CODING_AGENT_DIR"    # 指定它的环境变量
dir = ".pi/agent"              # 没设时用哪个，主目录下的
files = ["settings.json", "auth.json"]    # 它里面的文件。写了的，预设里还列出名字相近、有其中一个的目录（~/.pi-work）
also = ["PI_CODING_AGENT_SESSION_DIR"]    # 另几个说东西放在哪的变量：预设里设了的，一样在 ctx.env 里

[agent]
for = "pi"

[[agent.group]]
id = "session"
features = [{ id = "locate" }, { id = "records" }]
```

`bins` 只能包含字母、数字和 `-`、`_`、`.`、`+`；`resume`、`args` 里的参数只能包含字母、数字、空格和 `- _ = . : / , @ +`：它们原样写进命令行，不加引号。有别的字的清单装不上。

恢复是子命令的写 `subcommand`，安装的命令和包名不一样的写 `install`，定时任务「需要确认时」四种各加什么参数也写在 `args` 里：

```toml
[program]
id = "aide"
name = "Aide"
bins = ["aide"]
resume = { subcommand = "resume" }           # aide resume <会话号>
setup = { install = "curl -fsSL https://aide.example.com/install.sh | sh" }

[program.args]
model = "--model"
prompt = "--prompt="                         # 第一条消息前面的参数。不写：跟在 -- 后面；以等号结尾的连着写
read_only = "--mode plan"                    # 四种都是程序没有的不写
accept_edits = "--mode edits"
auto = "--mode auto"
skip_all = "--yes"
```

## 消息

`[program]` 只是定义，kuaid 照着用，不发消息。各组收到什么见各自的一篇。

这几条要请求里的 `ctx.program` 分得清：全名是 `<插件名>/<id>`，程序表里的是编号本身。一个插件只做一家程序。

## 时限和出错

- 几个插件都能做同一家的同一组时，随 Kuai 提供的在前，另装的照装的先后。用户可以指定：「管理此主机」的「AI 程序」页的「提供方」，或 `kuai plugin use <程序> <插件> --group <组>`（写 `auto` 是改回自动）。
- 没有指定时，起不来的那一家一小时内不再用，换下一家。指定了的不换：它起不来、这个版本它做不了、更新以后还没重新确认时，这一组就没人做。停用、卸载它，指定的也一起去掉。
- 做不了 `screen` 的动作时，有别的能做，提示用户换一个。

## 调试

从零做一家程序，照这个先后：

1. 清单里先写 `[program]` 和两个组各一个功能点（`locate`、`view`），`kuai plugin dev .`。
2. `kuai session new -- <命令>` 在终端里起那个程序，`kuai plugin log <插件名> -f` 看 kuaid 问了什么、屏幕长什么样。
3. 一样一样做：`view`（停在输入框、在干活）→ `locate` → `records.read` → 发话、打断 → `launch` → 提问、菜单 → `caps`、`resume`。文件一改马上生效，会话不用重开。
4. 把各种画面开出来，各 `kuai plugin record` 一份样本。
5. `kuai plugin check .` 过了，`kuai plugin remove <插件名>`，再照正常的装法 `add`、`enable` 一遍。

```sh
kuai plugin programs                     # 各家程序的各组现在由谁做
kuai plugin use pi pi-agent              # 指定由谁做；--group screen 只指定一组
kuai programs                            # 装没装、版本、登录
kuai api talk.inspect '{}'               # 各个终端认成了什么
```
