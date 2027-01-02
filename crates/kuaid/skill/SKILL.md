---
name: kuai
description: 用 kuai 命令操作 Kuai 在此主机上的常驻进程：列出、查看、新建、输入、结束终端和对话会话，读取其他终端的输出，新建 Claude Code、Codex、OpenCode、Antigravity、pi 对话会话派活并等待回复，在用户看得见的终端中运行耗时的命令并等它结束；管理定时任务、归档、仓库和项目、预设、主机和 SSH 主机、端口转发、发送到终端的文件、代理、插件、通知渠道、网页访问；查看、创建合并请求，把 Word、Excel 等文件转成文字；查看订阅额度和可用的模型；经 --host 在其他主机上做这些。在 Kuai 打开的终端或对话会话中（环境变量有 KUAI_TERM），或用户提到 Kuai、其他终端或会话、派活给其他 AI、定时任务、合并请求、端口转发、插件、额度时使用。
---

# kuai

`kuai` 操作它所在主机上的 Kuai 常驻进程（kuaid）。会话、定时任务和各种名单都保存在 kuaid 中，Kuai 桌面端显示的是同一份，改动立即可见。

## 基本

- 找不到 `kuai` 时用 `~/.kuai/bin/kuai`（Windows：`%USERPROFILE%\.kuai\bin\kuai.exe`）。报告无法连接常驻进程时先运行 `kuai daemon start`。
- 选项以帮助为准：`kuai help <命令>`，例如 `kuai help session send`。
- 要解析输出就加 `--json`：字段为英文 snake_case，持续输出每行一个 JSON。时间为 RFC 3339，例外：`session events` 原样转发的事件、对话记录条目的 `at`/`end`（毫秒）。表格给人看，格式不保证。`-q` 只输出编号，没有编号的不输出。原样输出内容的 `fs read`、`task screen`、`archive show --screen` 不接受 `--json`、`-q`。批量命令的目标写 `-` 表示从标准输入逐行读取。
- 退出码：0 成功；1 失败（含等待超时、程序等人确认）；2 用法错误、目标有歧义或缺少确认；3 已取消。错误写在标准错误。
- 指定对象用编号最可靠（会话 `t…`）。名称须唯一，重名时报错并列出候选。
- 在 Kuai 打开的会话中，`KUAI_TERM` 是当前会话的编号，`--current` 指它。
- 文字随系统语言，`KUAI_LANG=en` 改为英文；`--json` 不受影响。
- 示例按 bash 写；PowerShell 中 `id=$(…)` 写成 `$id = …`。

## 规矩

- 查看类命令（`list`、`show`、`capture`、`search`、`runs`、`screen`、`export`（不写文件的）、`status`、`quota`、`models`、`log`、`forge requests`、`fs preview`）随时可用。
- `send`、`keys` 只发给本次自己新建的会话，或用户点名的会话：其他会话可能是用户正在使用的终端，或正在干活的 AI。
- 结束、删除、归档会话，修改用户的数据（预设、任务、主机、SSH 主机、代理、通知渠道、托管平台、MCP 服务等），须用户点名。其中结束、归档会话，删除（文件、工作树、名单中的项、保存的密码）和覆盖已有文件的命令，不在终端中运行时须带 `--yes`，否则以退出码 2 拒绝执行：用户明确同意后才加；支持 `--dry-run` 的先预览。
- 自己新建的会话用完后保留，用户可在 Kuai 中查看；用户要求时再结束。
- 安装、启用插件（它的代码以用户的身份运行），开启网页访问，创建合并请求、发送测试通知（别人看得到），须用户要求。
- 密码、口令经标准输入传入（`--stdin`），不写进命令行参数、文件或输出；只能输入的（`名称=值` 里的密码），由用户在终端中运行。
- `kuai daemon stop` 结束此主机上的全部会话（跑着 AI 程序的终端按休眠留着），用户明确要求才执行；`restart`、`upgrade` 保留会话，也须用户同意。

## 会话

会话都是终端，分普通终端（`terminal`）、SSH 连接（`ssh`）。终端里的 Claude Code、Codex、OpenCode、Antigravity CLI、pi 和插件支持的程序，Kuai 认出它的对话后算对话（`--kind chat`，JSON 里带 `talk`）：`send`、`capture` 按对话收发，加 `--enter`、`--area` 等终端选项时按终端画面。

```sh
kuai session list --json        # --kind terminal|ssh|chat，--repo <仓库>
```

常用字段：`term` 编号、`kind`、`label` 列表中的名称、`cwd`、`alive`、`state` 在做什么（`running` AI 程序在工作、`waiting` 在等人确认、`idle` 其他、`asleep` 已休眠、`closed` 已结束）、`program` 其中的 AI 程序、`programs` 除 shell 外正在运行的程序、`last` 最后一行、`idle_ms` 距上次输出的毫秒数、`talk.status` 对话的状态（`starting`、`idle`、`running`、`waiting` 等待确认、`stopped`、`failed` 未能启动、`unsent` 首条消息未发送：原因在 `talk.error`，`kuai session restart <会话>` 重试）、`slept` 终端已休眠（AI 程序已结束，画面留着，`programs` 是休眠前的程序；`waking` 正在恢复，`failed` 上次没接上的原因）。

休眠的照常 `capture`（对话是记录，终端是存下的画面）；`send`、`keys` 往里输入即恢复：接回原来的会话，程序就绪后交出输入的字。只恢复、不输入用 `kuai session wake <会话>`。

查看其他会话的内容：

```sh
kuai session capture <终端>                                        # 当前屏幕
kuai session capture <终端> --area history -n 200 --join-wrapped   # 滚动历史末尾 200 行，合并自动折行
kuai session capture <对话> -n 20                                   # 对话：最近 20 条消息
kuai session search '<文字>' -n 10 --json                           # 在各 AI 程序保存的全部对话中查找，新的在前；--program <程序>
```

在用户看得见的终端中运行命令（测试、构建、开发服务器等，不放在自己的后台进程中）：

```sh
id=$(kuai session new -q --cwd <目录> --name <名称>)
kuai session send "$id" 'npm test' --enter --wait --timeout 10m   # 等命令运行完，输出新增的内容
kuai session send "$id" 'npm run dev' --enter                      # 不会自己结束的（开发服务器、REPL、AI 程序）不加 --wait
kuai session capture "$id" --area history -n 100
kuai session keys "$id" Ctrl+C
```

- `--wait`（终端）：等命令启动的程序都结束、输出停下后，输出发送后新增的内容；`--timeout` 从发送前算起（含等 shell 就绪），到了输出已有内容，退出码 1。PowerShell 的 `Start-Sleep` 这类不启动程序的命令，有输出的停下 1 秒、没有输出的满 5 秒就算结束。终端里已有程序在运行（AI 程序、ssh、REPL）时，发送的是给它的输入，等它的输出停下 5 秒。休眠的终端从恢复好起算，恢复失败报原因，退出码 1。
- 也可以新建时直接运行：`kuai session new -q --cwd <目录> -- <命令>`（不等待）。换 shell 加 `--shell <编号>`（见 `kuai session shells`）。

向终端输入：

```sh
kuai session send <终端> '<文字>' --enter    # 默认以粘贴方式输入；--no-paste 逐字输入
kuai session keys <终端> Up Enter            # 键名：Enter、Esc、Tab、Shift+Tab、Up、Ctrl+C、F5、a 等；有一个不认识则全部不发送
```

以预设新建终端：`kuai session new --preset <预设>`（预设见 `kuai preset list`）；只写 `--preset` 用默认预设。预设运行的是 AI 程序时可以带首条消息：`kuai session new --preset <预设> '<首条消息>'`。不给预设也不给命令只开 shell。

派活给其他 AI 并等待回复：

```sh
kuai session new --chat codex --cwd <目录> --name <名称> '<任务说明>' --wait   # 编号写在标准错误：已新建 t…
kuai session send <对话> '<追问>' --wait
```

- `--chat` 接能开对话的程序（`claude`、`codex`、`opencode`、`agy`、`pi`，插件支持的写 `插件名/编号`）或运行它们的预设名称；其他程序开成终端（`kuai session new --preset <预设>`）。
- `--wait` 只输出这句话所在那一轮里它之后的内容（`--json` 时每行一条，同样只含这一轮）；排在前面的话、别人插的话的回复不算。`--timeout` 从发出消息算起。
- `--model`、`--effort` 指定模型、思考深度，`--tier` 指定速度档，`--mode` 指定权限模式：`supervised` 每次询问、`edits` 自动接受修改、`plan` 规划（只读）、`auto` 自动、`full` 完全访问；默认 Claude 为 `full`（root 上为 `auto`），Codex 为 `auto`，OpenCode 为 `edits`，其他照程序自己的设置；预设的命令里写了的照它。此主机可用的：`kuai models <程序或预设>`。`--chat` 和 `models` 先按预设找，再按程序名。
- 任务说明中写明能否修改文件、修改范围；只要结论的用 `--mode plan`（Codex 没有，在任务说明中写明不得修改）。
- 耗时长的不加 `--wait`（或加 `--timeout`），之后看 `kuai session show <对话> --json` 的 `talk.status`，`idle` 后 `kuai session capture <对话> -n 20` 取回复。
- 干活时发的消息排队，等当前步骤完成才送到。要它马上看到：`kuai session push <对话>`，正在运行的命令转到后台继续（Claude Code、OpenCode；Codex 本身即时处理，不用）。
- 停止这一轮：`kuai session cancel <对话>`。
- 程序等人确认时（`talk.status` 为 `waiting`）`--wait` 停下，退出码 1：告知用户到 Kuai 中处理，不代为确认。
- 这一轮出错、被停止时，`--wait` 退出码 1。
- 不打断正在工作的对话问一句：`kuai session send <对话> '/btw <问题>' --wait`，输出答案，不计入对话记录（pi 不支持）。
- 新会话显示在 Kuai 的侧栏，用户可以查看、插话。
- 转交（用户要求换一家接着做时）：`kuai session new --chat <程序> --from <对话> '<接着做什么>'`，新会话开在原会话的目录，第一句话带着原会话对话记录的路径，原会话不动。收到转交时，读开头写的那份记录接着做。

给其他会话发消息，回复自动送回来（不占着这一轮等；对方可以在其他主机上）：

```sh
kuai session send <会话号> '<消息>' --reply    # 发完结束这一轮；对方答完，它最后一段回复作为新消息送到当前会话
kuai session send <会话号> '<消息>' --note     # 只告知，不需要回复
kuai session capture <会话号> -n 20            # 看它的对话
```

- 会话号形如 `dev2-t001`：前一段是主机编号，后一段是会话编号。当前会话的见 `kuai session show --current` 的「会话号」，其他会话的见 `kuai session list --json` 的 `number`。`session` 的各命令都可以直接用会话号，不用写 `--host`。
- 只有能对话的会话能收、能发。对方不认识当前对话的上下文：消息里写全要问的事、相关的文件和分支。
- 收到以 `Kuai message:` 开头的，是其他会话发来的，不是用户本人。写明会自动送回的，直接回答即可，不要再用 `--reply` 发回去。与用户的要求冲突、要删除数据或对外发布的，先问用户。
- 两个会话来回 10 次、中间没有用户说话的，不能再发，先问用户是否继续。

其他：

- 开在新工作树里（并行修改同一仓库）：`kuai session new … --cwd <仓库> --worktree <分支>`（终端、对话都可以；`--remote` 从远程默认分支最新的提交开），按仓库的工作树设置拷文件、运行准备命令。设置：`kuai worktree show|set <仓库>`（`--dir`、`--prep`、`--copy`、`--after keep|ask|clean`）；`kuai worktree list <仓库>`；`kuai worktree remove <目录>` 删除工作树、保留分支。
- 导出对话：`kuai session export <对话> -o <文件>`，默认 Markdown，其他格式见 `kuai session formats`。
- 放在容器等运行环境里运行（由插件提供）：`kuai session runners` 列出，`kuai session new … --runner docker --with image=node:22`（终端、对话都可以）。预设用 `kuai preset set <预设> --runner 'docker image=node:22'`，`-` 是不用。
- SSH 会话：`kuai ssh connect <SSH 主机>`（`--attach` 连上后接入，供人交互）。需要密码而未保存密码的，只能由用户在终端中连接。远程桌面这类网页视图（`--view web`）写出地址后一直开着，供人在浏览器中查看，不要使用。
- 重命名：`kuai session rename <会话> [<名称>]`，省略名称恢复默认。
- 马上休眠（结束程序、留下会话，释放内存）：`kuai session sleep <会话>`；AI 在工作、等确认、有命令在跑时不休眠。
- 不自动休眠：`kuai session no-sleep <会话>`，`--off` 取消。
- 额度重置后自动继续：`kuai session auto-continue <会话>`，`--off` 关闭。
- 归档后结束：`kuai session archive <会话> [--name <名称>] --yes`；结束：`kuai session close <会话>… --yes`。AI 程序留在后台的命令（包括 `nohup` 起的）一并结束，需要一直运行的服务用 systemd、tmux 或 Docker 启动。继续归档、继续定时任务运行的对话在 Kuai 中操作，命令行暂不支持。
- `kuai session attach`（`--read-only` 只看，`--detach-key` 换退出键）供人交互接入，不会自行结束，不要使用。`kuai session events --json`（`--target <会话>` 只看一个，`--since <修订号>` 接着上次）、`kuai session list --watch` 持续输出，须加超时。

## 归档

结束前保存下来的会话：终端内容或对话记录。

```sh
kuai archive list --json
kuai archive show <归档>              # --screen：原样输出保存的终端画面
kuai archive export <归档> [-o <文件>] # 把对话导出为 Markdown，不写 -o 则直接输出
kuai archive rename <归档> <名称>
kuai archive delete <归档>… --dry-run
```

## 定时任务

到点在此主机上新建会话，运行所选预设并发送首条消息；时间默认按此主机的时区。

```sh
kuai task list --json
kuai task show <任务>
kuai task runs [<任务>] -n 10 --json    # 运行记录
kuai task screen <运行>                 # 运行结束时的终端画面
kuai task export <运行> [-o <文件>]     # AI 程序在这次运行中的整段对话，Markdown
kuai task step <运行> 2                 # 第 2 步的输出；省略序号时列出各步
kuai task answers <运行>                # 自动回答了什么，依据哪条规则
kuai task stop <运行>                   # 停止运行；在等重试的，取消重试
kuai task redo <运行>                   # 重试运行后失败的步骤（如创建合并请求），不重新运行任务内容
kuai task kinds --json                  # 可用的任务种类、步骤，和各自要填的项
kuai task triggers --json               # 可用的触发器，和各自要填的项
kuai task run <任务> --wait             # 立即运行，等命令结束或 AI 程序回答完，输出最后一行
kuai task enable|disable <任务>…
kuai task add --name <名称> --preset <预设> --prompt '<首条消息>' --repo <仓库> --schedule 'weekdays 09:00'
kuai task set <任务> <要改的选项>
kuai task delete <任务>… --yes          # 连同运行记录
```

- `--schedule`：`manual`、`hourly`、`daily 09:00`、`weekdays 09:00`、`weekly 1,3,5 09:00`、`once 2026-12-24 09:00`，或 cron 表达式。
- `--tz`：`--schedule` 按哪个时区，如 `Asia/Shanghai`；`host` 为此主机的时区（新建时默认）。用户按所在地说时间、主机在别的时区时使用。
- `--on <触发器> --with <名称>=<值>`：由触发器运行，如 `--on file --with path=/srv/data`（文件有改动）、`--on git --with repo=<仓库>`（远程仓库有新提交）；`--on -` 不用。
- `--before <步骤>`、`--after <步骤>`：运行前后的步骤，可重复，按先后执行。`'command npm ci'`、`'check git diff --quiet'`、`'worktree remote'`（仅运行前），或 `'插件名/编号 名称=值'`。会替换原有步骤；以 `+` 开头时加在原有步骤之后，`-` 清空。运行后的步骤只在运行成功后执行。
- `--job 'command <命令>'`、`--job '插件名/编号 名称=值'`：不运行 AI 程序，直接运行命令或插件的任务，退出码 0 为成功。
- `--runner '插件名/编号 名称=值'`：在运行环境中运行；`preset`（默认）按预设，`-` 不使用。步骤仍在主机上运行。
- 无人回答时（均默认不设，未写明的一律等待用户）：`--answer-within 2h`（等待回答最多多久，超过后结束本次运行）；`--on-quota wait|stop`（额度用完时等待重置后继续，或结束本次运行）；`--retry 2 --retry-every 10m`（没成时重试）；`--answer '<类别> <匹配内容> = <回答>'`：自动回答，可重复，`deny` 优先，其余自上而下匹配，`*` 匹配任意文字，如 `'command npm test* = allow'`、`'edit .env* = deny'`、`'web docs.example.com = allow'`、`'question 是否提交 = 不提交'`（`first` 选择第一项）。`&&` 等连接的命令每一段都有规则允许时才允许。同样 `+` 追加、`-` 清空。只按用户明确同意的范围添加允许规则。
- 其他选项：`--model`、`--effort`；`--confirm default|read-only|accept-edits|auto|skip-all`（程序需要确认时）；`--check <命令>`（运行前检查：退出码不为 0 时跳过这次，不开程序）；`--worktree no|head|remote`（每次运行新建工作树）；`--trust yes|no`（替程序信任运行目录）；`--keep N`（保留最近 N 次运行的会话，0 全部保留；交互的 AI 程序不用此项，回答完闲置 10 分钟后结束）；`--missed catch-up|skip`（错过的运行：补运行最近一次，或跳过。运行到一半主机重启的：前者开机后接着原来的会话运行，后者记为已中断）；`--overlap skip|run`；`--notify-done yes|no`（跑完时也通知；等待确认、启动失败总会通知）；`--enabled yes|no`；`--command`（自定义运行命令）；`--from <JSON 文件>`。部分选项写 `-` 表示清空或用默认，见 `kuai help task add`。

## 仓库、项目、预设

这些是 Kuai 中的名单：增删不移动、不删除目录。`repo status`、`fetch`、`pull` 按名单批量查看、获取、拉取（仅快进），其余 Git 操作直接用 git。

```sh
kuai repo list | add <目录>… | remove <仓库>… | rename <仓库> [<名称>]   # add 登记所在 Git 仓库的根
kuai repo status [<仓库>…]                       # 分支、改动数、与上游相差的提交数
kuai repo fetch [<仓库>…] [--prune] | pull [<仓库>…]   # 省略仓库时为名单中的全部
kuai repo message [<仓库>] [--amend]             # 请 AI 程序根据已暂存的改动写提交说明，只输出、不提交，占用其额度
kuai oneshot status | set <程序或预设> [--model <模型>] [--effort <深度>] [--tier <速度>] | clear   # 写提交说明、整理记忆用的程序
kuai project list | show <项目> [--note] | rename <项目> <名称> | delete <项目>…   # --note：会话开始时交给 AI 程序的说明
kuai project add <名称> [--start <起始目录>] [<其他目录>…] | start <项目> <目录>
kuai project add-dir <项目> <目录>… [--about <说明>] | remove-dir <项目> <目录>…   # --about 写目录的用途，已在其中的更新说明
kuai preset list | show <预设> | add | set <预设> | delete <预设>…
kuai preset default [<预设> | --none]
```

项目是一个起始目录和其他目录（Git 仓库、其中的子目录、普通目录）。会话在起始目录中打开，AI 程序就知道项目有哪些目录、可以读写，不用另加选项；目录里套着的仓库自动列出。更改后，已打开的会话重启后生效。

预设是新建终端时运行的命令：`--name`、`--command`（在 shell 中运行的命令）、`--resume`（继续上次对话的命令）、`--hosts all|none|<主机>,…`（在哪些主机上使用，默认所有主机，`-` 是命令所在的主机）、`--program <编号>|auto|none`（命令是包装脚本、别名时指定它运行的 AI 程序，如 `claude`；默认按命令识别）、`--home <目录>`（程序的配置目录，即 `CLAUDE_CONFIG_DIR`、`CODEX_HOME`；另一个目录是另一个登录）、`--from <JSON 文件>`。内置预设只能改 `--hosts`，不能删除。预设各台主机共用一份；默认预设不在某台上使用时，那台用列表中的第一个。`preset default` 查看或设置默认预设：桌面「新终端」和 `session new --preset` 运行它。

## 合并请求

GitHub、GitLab 随 Kuai 提供，其他托管平台由插件提供；报告未安装、未启用时告诉用户。GitHub 等平台的 PR 也叫合并请求。

```sh
kuai forge requests [--repo <仓库>] [--branch <分支>] [--state open|merged|closed|all] --json   # 默认当前目录的仓库、未合并的
kuai forge checks [<提交>…] [--repo <仓库>] --json      # 提交的检查（CI），默认 HEAD
kuai forge create --title '<标题>' --body - [--source <分支>] [--target <分支>] [--draft] < 描述   # 来源分支须已推送
kuai forge list [--check] | test <主机名>               # 用到的平台、令牌能否登录
kuai forge types | set <主机名> --forge <平台> | delete <主机名>   # 自己架设的，指定是哪种平台；令牌由用户在 Kuai 中填写
```

## 主机

Kuai 主机菜单中的主机（经 SSH 连接、各装一个 kuaid）。名单在各台主机之间同步，在一台上添加、移除，各台都变。

```sh
kuai host list | show <主机>
kuai host add <名称> <目标> | set <主机> | delete <主机>…   # 目标：user@host、ssh://user@host:port 或 ~/.ssh/config 中的别名
kuai host test <主机>                                      # 测试连接，不安装、不启动 kuaid
kuai host code [<编号>]                                    # 此主机的编号（会话号的前一段），带编号的是更改；- 随机生成
kuai host secret set <主机> --stdin | delete <主机>…        # 登录密码或私钥口令，只能存、删
kuai host forward <主机> <端口> [--listen <端口>]           # 将主机上的端口转发过来，按 Ctrl+C 停止
kuai host invite [--address <公网地址>]                     # 生成加入码并等待新主机加入，10 分钟内有效；须在后台运行
kuai host join <加入码> [--from <user@host:port>]           # 让此主机加入已有主机的名单
kuai host allow <主机> [--code <设备码>] | deny <主机>       # 允许、不允许它连接其他主机
kuai host ask [--cancel] | leave                           # 请求允许此主机连接其他主机；退出名单
kuai host succeed <新主机> --from <原主机>                  # 重装系统后重新加入的接替原来的；新主机是本机时写 -
kuai host renew                                            # 克隆出来的主机更换标识并退出名单
```

- `invite`、`join`、`allow`、`deny`、`ask`、`leave`、`succeed`、`renew` 和 `delete` 会改变哪台主机能登录哪台：只在用户明确要求时运行，加入码不要写进文件或发给别人。
- 加 `--host <主机>` 在那台主机上执行，例如 `kuai --host dev session list`；名单中 A 名下的 B 写作 `A>B`。命令的路径参数（相对路径和 `~`）从那台主机的主目录算；`--from <JSON 文件>`、`ssh import <来源> <文件>`、`ssh export <文件>`、`ssh key import <文件>`、`api --input`/`--output` 读写的是运行 kuai 的这台电脑上的文件。`daemon upgrade` 不支持 `--host`。不能和 `--current` 同用。
- 主机的选项：`--jump`（跳板机）、`--identity-file`、`--forward-agent yes|no`、`--password-auth yes|no`、`--start-dir`、`--auto-connect yes|no`、`--enabled yes|no`、`--from <JSON 文件>`。
- 不经 SSH 的（WSL 随 Kuai 提供，容器等由插件提供）：`kuai host add <名称> --reach docker-reach/docker --with container=web`，可用的见 `kuai plugin reaches`。
- `host forward` 在执行命令的主机上监听（带 `--host` 时是那台，输出里写明）；不会自行结束，须在后台运行并加超时，用完结束它。

## SSH

Kuai「远程」页的数据，由此主机发起连接；和名单中的主机自动同步（见「同步」）。

```sh
kuai ssh host list [--group <分组>] | show <主机> | add <名称> <目标> | set <主机> | test <主机> | delete <主机>…
kuai ssh group list | add <名称> [--parent <分组>] | set | rename | move | delete
kuai ssh secret list | set <主机> --stdin | delete <主机>…    # 只列出保存了密码的主机，读不出密码
kuai ssh forward list | add <名称> | set | start <转发>… | stop <转发>… | delete <转发>…
kuai ssh snippet list | add <名称> <命令> | set | delete
kuai ssh key list | show <密钥> | new <名称> [--type ed25519|rsa] | import <文件> | rename <密钥> <名称> | install <密钥> --to <主机> | delete <密钥>…
kuai ssh key scan | adopt <文件名> [--from <主机>]           # 各台 ~/.ssh 中未导入的私钥
kuai ssh import                                    # 列出此主机上可导入的程序
kuai ssh import <来源> [<文件或文件夹>] [--dry-run] [--update] [--groups source|none] [--into <分组>]
kuai ssh export <文件> [--format kuai|openssh|csv] [--group <分组>] [--hosts <主机>…] [--passwords] [--keys] [--stdin]
```

- 导入的来源：`ssh-config`、`xshell`、`putty`、`mobaxterm`、`securecrt`、`finalshell`、`windterm`、`tabby`、`winscp`（不给文件时读此主机上程序保存的会话，存着的密码一并导入），`electerm`、`csv`、`kuai`（须给文件）。已存在的（地址、端口、用户名相同）默认跳过，`--update` 改为更新。先 `--dry-run` 看结果。
- 导出：带密码、密钥的只能是 Kuai 文件，口令经 `--stdin` 传入；默认导出全部主机。

- 目标：`user@host`、`ssh://user@host:port` 或 `~/.ssh/config` 中的别名。主机的选项：`--group`、`--jump`、`--key <密钥>`、`--route auto|direct|<主机>`、`--forward-agent yes|no`、`--password-auth yes|no`、`--start-dir`、`--run <快捷命令>`、`--note`。没选密钥的用分组的，再没有照 ssh 自己的（`~/.ssh`、ssh-agent）；`ssh key install` 装好后，没自己选密钥的主机改用装的这把。连接路径默认自动：先直连，不通再经名单中的其他主机。
- 不用 SSH 的（Telnet、FTP、VNC、容器等，由插件提供）：`kuai ssh host add <名称> --connect telnet/telnet --with host=10.0.0.5`，可用的见 `kuai plugin connects`。
- 端口转发：`--via <SSH 主机> --kind local|remote|dynamic --port <监听端口> --target <地址:端口>`。`local` 监听此主机的端口、转到 SSH 主机一侧；`remote` 相反；`dynamic` 是 SOCKS5 代理。例如将 SSH 主机 dev 上的 3000 端口转到此主机：

  ```sh
  kuai ssh forward add web --via dev --kind local --port 3000 --target 127.0.0.1:3000
  kuai ssh forward start web
  ```

- `ssh key new --passphrase` 需要交互输入，不要使用；`ssh key install` 可能要求输入密码。

## 同步

设置只有一份，名单中的主机共用：「远程」页的数据、插件、预设、通知渠道、托管平台、MCP 服务、额度和休眠等，包括密码、令牌。在一台上更改，各台都变，删除也一样；离线的主机上线后补上。

```sh
kuai sync status --json                       # 各台主机的同步状态，尚未生效的内容
kuai sync now                                 # 立即同步
```

## 文件

```sh
kuai fs list [<路径>] [-a] | stat <路径> | read <路径> | delete <路径>… [--dry-run]
kuai fs write <路径> [--create] < 内容      # 从标准输入写入，写完才替换原文件；覆盖已有文件须确认；--create：已存在则失败
kuai fs rotate <路径> [90|180|270]           # 将 JPEG、PNG、BMP 图片顺时针旋转并存回，不损失画质，默认 90
kuai fs preview <路径> [--agent]            # 将 Word、Excel、PowerPoint、CSV 等转成文字，--agent 截断到合适的长度
kuai fs preview <路径> --diff               # 比较两版：工作区和暂存区；--staged、--commit <提交> [--from <提交>]
kuai drop list --json                       # 用户拖入、粘贴到终端的文件（图片等），新的在前，含路径
kuai drop delete <名称>… --yes
```

用户说「刚发的图」「刚拖进来的文件」时先看 `drop list`。

## 插件

插件为 Kuai 增加功能：支持更多 AI 程序、预览文件、连接方式、运行环境、任务步骤、通知渠道、菜单命令、页面等，装在各台主机上。随 Kuai 提供的几个（`plugin list` 中标为内置）不用安装，不能卸载。

```sh
kuai plugin list | show <插件>                       # 装着的，各提供什么
kuai plugin search [<文字>] [--refresh]              # 插件库中有哪些；show 也能看没装的
kuai plugin add <名称、目录或 git 地址>… | enable <插件>… [--hosts all|<主机>,…] | disable <插件>   # 装好后须启用才运行；`enable` 不写主机时在此主机上启用，`disable` 在所有主机上停用；几个插件源中有同名的加 --source <插件源>。写几个时，没成的不影响其余，退出码非 0
kuai source list | add <地址> | remove <来源>          # 插件、技能、MCP 服务从哪查找：Git 仓库、MCP 目录、网站、主机上的文件夹。第三方的 Kuai 不审查，用户要求才添加、移除
kuai plugin outdated | update [<插件>…] | remove <插件> [--data]   # update 不写插件时更新全部有新版本的；新版本需要更多权限的，更新后须重新启用
kuai plugin auto-update [on|off]                    # 自动更新官方插件，各主机共用；用户要求才改
kuai plugin config <插件> [<名称>=<值>…]             # 查看或填写设置
kuai plugin commands [<位置>]                        # 菜单命令；运行：
kuai plugin run <插件名/命令> --repo <目录>          # 或 --file、--session、--commit、--branch、--link、--app
kuai plugin view <插件名/页面>                       # 以文字查看插件的页面、面板
kuai plugin programs | use <程序或 .扩展名> <插件|auto>   # AI 程序、文件由哪个插件提供
kuai plugin context [--cwd <目录>] [--program <程序>] # 插件在 AI 会话开头加的资料，没带上的写原因
kuai plugin log <插件> -n 50                         # 收发的消息、标准错误输出
```

编写插件：`kuai plugin new <目录>` 生成一个能运行的，`plugin check <目录>` 检查，`plugin call <目录> <方法> '<JSON 参数>'` 不安装直接问，`plugin dev <目录>` 开发模式运行（须用户同意）。清单、消息怎么写：<https://github.com/finmoor/kuai/tree/main/plugins>。

## 代理、额度、模型、通知、常驻进程

```sh
kuai proxy status | set <地址> | clear                      # 此主机新会话、程序和 git 使用的 HTTP 代理；用户要求才改
kuai quota [--provider claude|codex|agy] [--refresh] --json # 订阅额度：派活前查看剩余
kuai quota status | enable [--every <分钟>] | disable        # 定时查询用量的开关和间隔；用户要求才改
kuai quota auto-continue [on|off]                           # 额度重置后自动继续停下的会话；用户要求才改
kuai quota reset <程序或预设>                                # 使用一张重置卡，用掉不能退；用户点名才执行
kuai models <程序或预设> [--refresh] --json                 # 可用的模型、思考深度、速度档、权限模式
kuai programs [--refresh] --json                            # 各 AI 程序的版本、新版、登录状态
kuai notify list | types | kinds                            # 通知渠道（Webhook、Telegram 等）、能加的种类、发哪几类
kuai notify add <种类> <名称>=<值>… --name <名称> --on ask,task_failed | set <编号> | test <编号> | remove <编号>
kuai system [--all] --json                                  # 此主机的 CPU、内存、磁盘、网络、显卡、进程；--all：名单中的全部主机
kuai system processes [<关键词>] [--by-memory] --json         # 全部进程：CPU、内存、端口和启动它的会话
kuai system ports [<关键词>] --json                          # 正在监听的 TCP 端口，和监听它的进程、会话
kuai system end <PID>… --yes                                 # 结束进程；自己启动的，或用户点名的
kuai ssh system <主机> --json                               # SSH 主机的，仅支持 Linux
kuai ssh file list <主机> [<路径>] | stat <主机> <路径>        # SSH 主机上的文件；路径从它的主目录算
kuai ssh file get <主机> <路径> [<目标>] | put <主机> <路径> [<目标>]   # 下载、上传，目录一并；目标已存在时加 --yes 覆盖
kuai ssh file mkdir <主机> <路径> | rename <主机> <路径> <新路径> | chmod <主机> <权限> <路径> | delete <主机> <路径>…
kuai status                                                  # 版本、运行时长、终端、任务、开机启动
kuai paths | version
kuai log [-f] [-n 100] [--since 10m]
kuai autostart status | enable | disable
kuai web status | enable [--port <端口>] | disable | login | revoke <浏览器>   # 在浏览器中使用此主机的 Kuai；login 生成一次性登录码
kuai awake status | enable | disable                         # AI 工作时阻止此主机睡眠；用户要求才改
kuai tray status | enable | disable                          # 在 Windows 通知区显示图标；用户要求才改
kuai sleep status | enable [--after <分钟>] | disable        # 休眠闲置的 AI 会话（跑着 AI 程序的终端；输入时接着原来的会话）；用户要求才改
kuai daemon start | stop | restart | upgrade
kuai daemon password status | set [--stdin] | clear          # Windows 主机：无人登录时常驻进程用的 Windows 密码；用户要求才改
```

## 技能

安装一次，Kuai 把它放进各程序读取的技能目录；多台主机之间自动同步，留在原处、不在 Git 仓库中的除外。

```sh
kuai skill list --json                        # 技能、哪些程序在用，各程序目录中自有的，和 install 装到的目录
kuai skill add <来源> [--skill <名称>]         # 来源：GitHub 的 所有者/仓库、Git 地址、主机上的目录（留在原处，--copy 复制一份）；有多个技能时不写 --skill 只列出
kuai skill search <关键词> --json              # 在各个来源中搜索；没有把握的先让用户挑
kuai skill show [<名称>]                      # 输出内容；不写名称输出本技能
kuai skill on|off <名称> <程序>               # 程序：claude、codex、opencode、agy、pi；用户要求才改
kuai skill update [<名称>…]                   # 用户要求才执行
kuai skill adopt <名称|文件夹>… [--move|--stay]   # 各程序目录中已有的由 Kuai 管理：链接默认留在原处，别的默认移到 Kuai；用户要求才执行
kuai skill remove <名称>                      # 各程序自有的也能删，先备份
kuai skill install|uninstall <目录>…          # 本技能装到上述程序以外的技能目录
```

- 用户要求才添加。在由 Kuai 启动的会话里添加的，要等用户在 Kuai 中允许才生效，告诉用户去「设置 › 技能」。
- 输出中有「需要留意」的内容（下载并运行程序、读取凭据、删除文件）时停下，告诉用户，不自行加 `--anyway`。

## MCP 服务

添加一次，由 Kuai 启动的各 AI 程序都能用；多台主机之间自动同步。各程序自行配置的照常生效，同名时用它自己的。

```sh
kuai mcp list --json                          # 服务、对哪些程序启用、上次检查的结果，和各程序自行配置的
kuai mcp add [--name <名称>] <网址>            # 请求头：--header <名称>=<值>
kuai mcp add [--name <名称>] <命令> <参数>…     # 环境变量：--env <名称>=<值>，写在命令前面
kuai mcp check [<编号>]                       # 连一次，列出工具；网址返回 401 的显示「需要登录」。有连不上的，退出码为 1
kuai mcp on|off <编号> <程序>                 # 程序：claude、codex、opencode、agy、pi；用户要求才改
kuai mcp search <关键词> --json                # 在各个来源中搜索；没有把握的服务先让用户挑
kuai mcp login <编号>                         # 打印网址，由用户在浏览器中登录，等到登录完成；各程序共用这一次登录
kuai mcp logout <编号>                        # 用户要求才执行
kuai mcp adopt <名称>… [--move|--stay]        # 各程序自行配置的由 Kuai 管理；用户要求才执行
kuai mcp remove <编号>                        # 各程序自行配置的写名称，原文件会先备份
kuai mcp update <编号>                        # 从目录添加的更新到新版本，先写出新的命令；用户要求才执行
```

- 用户要求才添加。在由 Kuai 启动的会话里添加的，要等用户在 Kuai 中允许才生效，告诉用户去「设置 › MCP」；开关、删除只能由用户操作。
- 密钥只写名称（`--env API_KEY`、`--header Authorization`），由用户在终端中运行后输入，不写进命令。
- 新开的会话才带上，已经开着的重新启动后生效。

## 项目记忆

一个项目一份，各 AI 程序共用；各台主机各存一份，离线的上线后补上；默认关闭，由用户开启，开启后各台主机、所有项目都使用。开启后，会话里直接有记忆：Claude Code 用自己的记忆目录，其他程序用 `kuai_memory` 的工具。以下命令用于在会话外查看和管理，默认指当前目录的项目，用 `--dir <目录>` 换。

```sh
kuai memory list --json                       # 此项目的记忆；projects 列出各台主机上的全部项目
kuai memory search <关键词>                   # 包括已归档的
kuai memory read <名称>                       # 输出版本和内容
kuai memory save [<名称>] --about <说明> [--type feedback|user|project|reference] [--rev <版本>] [--only <主机>] < 内容
kuai memory archive|restore <名称>…
kuai memory only <主机> <名称>…               # 仅用于一台主机：- 为此主机，all 为所有主机
kuai memory peers                             # 各主机上的项目，哪些与此项目共用
kuai memory on [--import copy|none] | off     # 各台主机共用的总开关。用户要求才执行，以下四行也是
kuai memory range all|picked                  # 所有项目，或仅所选项目
kuai memory use | skip                        # 在此项目中使用、不使用
kuai memory use | skip --program <程序>       # 此程序使用、不使用，适用于所有项目
kuai memory share <序号>…                     # 与 peers 列出的几个共用，其余的取消；都不共用写 share --none
kuai memory tidy [--own | --session <会话>]   # 用 AI 整理，消耗用户的额度，用户要求才执行
kuai memory result | undo [<序号>…]           # 上次整理的改动，撤销
kuai memory remove <名称>…                    # 用户要求才执行
```

- 只记以后用得着、代码和 git 记录里看不出来的：用户的要求（附原话）、决定和原因、查明的缘由。不记密钥和个人信息。
- 只在此主机上成立的（绝对路径、本机的工具和地址）加 `--only -`；只在另一台上成立的写那台的名称。
- 修改已有的要带 `--rev`；提示内容已变化时重新读取、合并后再存。

## 直接调用接口

没有对应命令的功能用 `kuai api <方法> '<JSON 参数>'`，输出 JSON；`--input <文件>` 随请求发送数据，`--output <文件>` 保存响应数据。方法名为 `对象.动作`，例如 `session.list`、`chat.caps`、`task.get`。PowerShell 5.1 会去掉参数中的引号，改从标准输入传：`'{"agent":"codex"}' | kuai api chat.caps -`。
