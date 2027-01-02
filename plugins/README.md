# Kuai 的插件

插件往 Kuai 里加东西：认得一家新的 AI 程序、预览一种文件、打开压缩包、多一个通知渠道、菜单里多一条命令。它是主机上的一个独立进程，和 kuaid 用标准输入输出说话，任何语言都能写；用 Node.js、Python 写的有现成的 SDK。

随 Kuai 提供的和另装的走同一条路，能做的一样多。

## 能做什么

一个插件可以做其中几样。每样有一篇开发文档，和一个能装、能照着抄的外挂插件：

| | 文档 | 外挂插件 |
|---|---|---|
| 让 Kuai 认得一家 AI 程序 | [AI 程序](docs/program.md) | [`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)、[`pi-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/pi-agent)、[`antigravity-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/antigravity-agent)；只在终端里用的 [`qwen-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/qwen-agent)、[`kimi-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/kimi-agent)、[`copilot-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/copilot-agent) |
| 启动、恢复、认会话，读和搜索对话的记录，问一句答一句 | [会话](docs/session.md) | 同上 |
| 认画面，在对话里发话、打断、回答、换模型 | [画面和操作](docs/screen.md) | 同上 |
| 额度用了多少 | [额度](docs/quota.md) | [`opencode-budget`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/opencode-budget)：OpenCode 本月花费占预算的百分之几 |
| 带上用户在 Kuai 里加的 MCP 服务、会话所在的项目 | [带上 MCP 服务和项目](docs/carry.md) | [`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)、[`qwen-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/qwen-agent) |
| 自带 MCP 服务，给各家 AI 程序用 | [MCP 服务](docs/mcp.md) | [`team-kit`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/team-kit)：团队用的一组 |
| 自带技能，放进各家 AI 程序的技能目录 | [技能](docs/skill.md) | 同上 |
| 列出公司内部的技能、MCP 服务，供搜索和添加 | [技能和 MCP 目录](docs/catalog.md) | 同上 |
| 每个 AI 会话开头加一段资料 | [背景资料](docs/context.md) | 同上 |
| 读写项目记忆 | [项目记忆](docs/memory.md) | [`remember`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/remember)：把对话中的一条消息记到项目记忆 |
| 预览一种文件，对比它的两版 | [文件预览](docs/preview.md) | [`notebook`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/notebook)：Jupyter 的 `.ipynb`；[`sqlite`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/sqlite)：SQLite 数据库，用 Python 写的 |
| 把一种文件当目录打开 | [文件系统](docs/files.md) | [`archive`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/archive)：zip、tar、tar.gz、tgz |
| 自动列出一批主机 | [主机来源](docs/hosts.md) | [`tailscale-hosts`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/tailscale-hosts)：Tailscale 网络里的主机 |
| 不经 SSH 连接一台主机 | [接入方式](docs/reach.md) | [`docker-reach`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-reach)：Docker、Podman 容器；[`wsl-reach`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/wsl-reach)：WSL 发行版 |
| 在「远程」页里不用 SSH 连接 | [连接方式](docs/connect.md) | [`telnet`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/telnet)：Telnet 设备；[`docker-shell`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-shell)：容器的 shell；[`ftp`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/ftp)：FTP 服务器上的文件；[`vnc`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/vnc)：VNC 远程桌面；[`rdp`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/rdp)：Windows 远程桌面 |
| 从密码管理器取密码 | [密钥来源](docs/secret.md) | [`keepassxc`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/keepassxc)：KeePassXC 的数据库；[`onepassword`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/onepassword)：1Password |
| 看托管平台上的合并请求和检查，创建合并请求 | [托管平台](docs/forge.md) | [`github`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/github)：GitHub；[`gitlab`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/gitlab)：GitLab |
| 把发生的事发到外面 | [通知渠道](docs/notify.md) | [`ntfy`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/ntfy)：发到 ntfy |
| 自己盯着什么，出了事报 | [通知类型](docs/notice.md) | [`disk-watch`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/disk-watch)：磁盘将满 |
| 发生了事、会话的状态变了告诉插件 | [订阅](docs/events.md) | [`worklog`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/worklog)：各仓库每天 AI 工作和等待的时长；[`http-api`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-api)：给灯、按键和脚本用的 HTTP 接口；`disk-watch` |
| 叫定时任务运行 | [触发器](docs/trigger.md) | [`http-trigger`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-trigger)：收到一个 HTTP 请求 |
| 定时任务运行什么 | [任务种类](docs/job.md) | [`http-check`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-check)：检查一个网址 |
| 定时任务运行前后做什么 | [任务步骤](docs/step.md) | [`git-publish`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/git-publish)：提交、推送、创建合并请求 |
| 会话放到容器、沙盒里运行 | [运行环境](docs/runner.md) | [`docker-runner`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-runner)：Docker、Podman 容器 |
| 标题栏里加一个页面 | [页面](docs/page.md) | [`todo`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/todo)：待办列表；[`worklog`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/worklog)：工时；[`web-page`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/web-page)：把一个网页放进来，经主机打开 |
| 会话的详情里加一节 | [面板](docs/panel.md) | [`session-stats`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/session-stats)：按目录统计改动 |
| 菜单、输入框（打 `/`）、快速打开里加一条命令 | [命令](docs/command.md) | [`permalink`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/permalink)：复制网页链接；[`todo`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/todo)：添加待办；[`prompts`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/prompts)：把提示词插进输入框 |
| 认出一段字，点了打开 | [链接识别](docs/link.md) | [`issue-links`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/issue-links)：工单号、`#12`、提交号 |
| 输入框里打 `@` 时的候选 | [`@` 候选](docs/mention.md) | [`mention-git`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/mention-git)：提交、分支和标签 |
| 一种 shell 的写法、提示符 | [shell](docs/shell.md) | [`nushell`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/nushell)：Nushell |
| 把对话导出成一种文件 | [导出](docs/export.md) | [`export-html`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/export-html)：不联网也能看的网页 |
| 要用户填几样东西 | [设置](docs/settings.md) | `docker-runner`、`opencode-budget`、`http-trigger`、`git-publish`、`disk-watch`、`permalink`、`web-page` |

握手、心跳、出错、时限、问 kuaid、用 Rust 写，见[消息的收发](docs/protocol.md)。

### 随 Kuai 提供的

`builtin/` 下的包编进 kuaid，不用装，随 Kuai 更新，也不需要 Node.js：

| 包 | 插件 |
|---|---|
| `claude`、`codex`、`opencode` | 三家 AI 程序，各一个 |
| `office` | `office`：预览 Word、Excel、PowerPoint、CSV；`archive`：压缩包；`notebook`：Jupyter 笔记本 |
| `notify` | 通知渠道 Webhook、Telegram |
| `triggers` | 触发器「文件有改动」「远程仓库有新提交」 |
| `git` | `github`、`gitlab`、`mention-git`、`issue-links`、`permalink`、`git-publish` |
| `agy`、`pi` | `antigravity-agent`：Antigravity CLI；`pi-agent`：pi |
| `prompts` | 提示词 |
| `wsl` | `wsl-reach`：WSL 发行版作为主机 |

除了三家 AI 程序、`office`、`notify`、`triggers`，其余的在官方插件源里也有同名的一份，用 JavaScript 写，是上面各种功能的示例。这几个：

- 可以停用（`kuai plugin disable <名字>`），不能卸载、不能单独更新。
- 从官方插件源装过的，更新 Kuai 后换成随 Kuai 提供的，设置、令牌和数据接着用。
- 从别的插件源、git 地址、目录装过同名的，用装的那个。之后不能再装同名的；改它们时用开发模式（`kuai plugin dev <目录>`），那期间用目录里的。

### 对接灯、按键和脚本

不用写插件：

| 要做的 | 用什么 |
|---|---|
| 会话在等人、做完了、任务没跑成，请求一个网址 | 「通知」里的 Webhook |
| 灯、屏幕一直跟着会话的状态，按键停止、发话、运行任务 | [`http-api`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-api) |
| 收到一个 HTTP 请求就运行任务 | [`http-trigger`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-trigger) |
| 主机上的脚本 | `kuai` 命令，加 `--json` |

## 装、启用、选

```sh
kuai plugin search [文字]         # 插件库里有哪些：名字、说明、种类都找。--source 只看一个插件源，--refresh 现在就更新
kuai plugin show <名字>           # 没装的：介绍、启用后能做什么、更新记录；装着的：提供哪些功能、谁在用
kuai plugin add <名字|目录|git 地址>… # 装到 ~/.kuai/plugins/<名字>/。装上是「未确认」，不运行。--source 指定插件源
kuai plugin enable <名字>…        # 确认并启用
kuai plugin config <名字>         # 看设置；后面写 名称=值… 是填
kuai plugin list                 # 装着哪些
kuai plugin log <名字>            # 日志：收发的消息、标准错误输出、什么时候起停。-f 一直看着
kuai plugin outdated             # 哪些有新版本
kuai plugin update [名字…]        # 照安装时的来源更新，不写名字是全部有新版本的；新版多要权限的要重新 enable
kuai plugin auto-update [on|off] # 官方插件有新版本时自动更新，各台主机共用
kuai plugin disable <名字>        # 在所有主机上停用
kuai plugin remove <名字>         # 加 --data：它保存的数据、设置一起删
kuai plugin copy <名字> --to <主机>  # 装到另一台主机，在那边再 enable
kuai plugin programs             # 各家 AI 程序的各组现在由谁做
kuai plugin use <程序> <插件|auto> # 指定由谁做，--group 只指定一组
kuai plugin use .docx <插件|auto>  # 指定这种文件由谁打开
kuai source list                 # 有哪些来源
kuai source add <git 地址>        # 添加一个。GitHub 上的可以写成 所有者/仓库
kuai source remove <来源>         # 移除：从它装的照常能用，不再有新版
```

- `add`、`enable` 一次可以写几个：一个没成不挡着别的，最后写明哪几个没成，退出码不是 0。`enable` 一次列出各个会做什么，确认一次。
- 光写一个名字是插件库里的。目录要带路径，当前目录里的写成 `./<名字>`；目录、仓库的根上要有 `plugin.toml`。
- 插件库里是各个[插件源](#插件源)的插件：Kuai 官方的内置，别人的添加以后才有，Kuai 不审查。一天看一次有没有更新。取不到时用上次的，写明原因；写着「需要新版 Kuai」「仅支持 Windows」的装不了。
- 几个插件源里有同名的，一台主机只能装一个。不写 `--source` 时装官方的那个；官方没有、别的几个都有时要写明。
- 私有仓库：地址里带上登录 `https://<用户>:<令牌>@…`（令牌另存，各处不显示），或者先在那台主机上用 git 登录过。安装时不会问密码，登录不了就报错。令牌换了，用新的地址再 `add` 一次。
- 启用以后，插件的代码以你的身份在主机上运行，能做你能做的任何事。只装信得过的。
- 确认的是整个目录当时的内容：之后任何文件变了都要重新 `enable`。目录里有指到外面的链接、管道和设备的不给确认。
- 从另一台主机复制来的，确认时写明是哪台：来源是那台说的。密码不带过去。
- 按主机装、按主机选。
- 界面上：「设置」的「插件」页装、启用、填设置、更新、卸载，「管理此主机」的「AI 程序」页的「提供方」一列选由谁做。手机在主机页的「插件」「AI 程序」里，只能按整家选。

## 写一个

```sh
kuai plugin new my-plugin         # 生成一个能运行的：清单、SDK、main.js。用 Python 写的加 --lang python
cd my-plugin
kuai plugin check .               # 不安装：查清单、起一次、握手、对样本
kuai plugin call . command.run '{"command": "hello", "target": {"kind": "file", "path": "/a.txt"}}'   # 不安装：问它一句，写错的说得出是哪里
kuai plugin dev .                 # 开发模式：直接运行这个目录里的代码，不用确认，文件改了自动重起
kuai plugin run my-plugin/hello --file main.js
kuai plugin log my-plugin -f      # 收发的每一行：→ 发给插件，← 插件发来，! 它的标准错误输出，· Kuai 说的（起来了、退出了、哪里写错了）
kuai plugin remove my-plugin      # 写完了：解除关联，再照正常的装法装一遍试试
```

照着改：清单里换成要做的那一样，`main.js`（Python 的是 `main.py`）里写它的方法。各篇开发文档的「清单」接在生成的那几行后面（不带方括号的行，如 `resident = true`，要挪到最前面）、「代码」换掉 `main.js`，就是一个能运行的插件。要做 AI 程序的，先后见 [AI 程序](docs/program.md#调试)。

`kuai plugin call` 后面是方法和它的参数，写几组就照先后问几句。谁发起的（`by`）不写就是你；写 `"by": {}` 试没人在场时。参数写 `-` 从标准输入读：PowerShell 5.1 会去掉参数里的引号，用这个办法。插件发来的、问人的写在标准错误里，`--wait` 是问完再听一阵。

开发模式：

- 不经确认就运行，只给自己写的代码用；界面上它的状态写「开发模式」。
- 改了文件，下次用到时重起；开着的页面马上重新打开。`node_modules`、`target`、`samples` 和 `.` 开头的不看，改了那里面的运行一次 `kuai plugin dev .`。
- 日志（`kuai plugin log`）各个插件都有，只在内存里留最近的约 512 KB，一行 8 KB 以内；开发模式的留 8 MB，一行 4 MB 以内。密码换成 `***`。

自己的测试可以用 [`sdk/stand.js`](sdk/stand.js)：替 kuaid 起插件、收发消息，[官方插件](https://github.com/finmoor/kuai-plugins-official)的 `test.js` 都是这样写的。只有测试用它，不用放进插件目录。

### 目录

```
plugin.toml        清单
main.js            代码（怎么起写在清单的 run）
kuai.js            SDK，原样留着；Python 的是 kuai.py
jsonl.js           也是 SDK：读程序存的对话，做 AI 程序的才有（plugins/sdk/jsonl.js，见 docs/session.md）
samples/<版本>/     录下来的画面，做 AI 程序的才有（<版本> 是那个程序的），kuai plugin check 用
```

装的时候整个目录拷走，所以要自成一体，不要有指到外面的链接。装上以后不会替你运行 `npm install`、`pip install`：依赖的包（`node_modules`）一起提交，或者打包成一个文件。

### 清单 `plugin.toml`

```toml
protocol = 4                   # 协议号，现在是 4。对不上的装不了
name = "my-plugin"             # 小写字母、数字、-、_，最多 64 个字
version = "0.1.0"
about = "打招呼"                # 一句话说它做什么
about_en = "Says hello"
run = ["node", "main.js"]      # 怎么起：在插件的目录里；第一个词是目录里的文件就用它，不是的照 PATH 找。Python 写 "python3"。只写了 shell、带网址的链接的不用写
needs = "Node.js 18 以上"       # 起不来时提示用
needs_en = "Node.js 18 or later"   # 界面是英文时用；不写用 needs
# resident = true              # 一直跑着，见 docs/notice.md。多数不用写

[uses]                         # 会用到什么，启用前给人看
net = ["api.github.com"]       # 会连的主机，"*" 是任意
run = ["git", "docker"]        # 会运行的程序
files = ["~/.ssh/config"]      # 插件目录、数据目录以外会读写的
env = ["GITHUB_TOKEN"]         # 会读的环境变量

[[command]]                    # 做什么就写什么，一样都不写的装了没用
id = "hello"
name = "打招呼"
name_en = "Say hello"
where = ["session", "file", "repo"]
# icon = "hello.svg"           # 图标：目录里的 SVG。不写用通用的
# os = ["linux", "macos"]      # 只在这些系统的主机上有。不写是都有；另有 windows
# clients = ["desktop", "web"] # 只在这些端上有。不写是都有；另有 mobile、cli
```

- 整个插件的几项（`name`、`run`、`resident`……）写在最前面：TOML 里写到第一个 `[[…]]` 后面的算那一样的。
- `[grant]` 是要用户给的权限，没写的用不了：`memory` 见[项目记忆](docs/memory.md)。
- `[uses]` 只给人看，不拦：启用前写「作者声明会用到：连接 api.github.com；运行 git、docker……未声明的不会被阻止。」四样用到哪样写哪样；什么都不用的只写 `[uses]` 这一行，整节没有的写「作者未声明……」。
  - 不用写的：交给它的文件、会话所在的仓库，`run` 里的解释器，Kuai 自己的命令和 `KUAI_` 开头的变量。
  - `run` 的程序照插件的 `PATH` 找一遍，没有的写「未找到 docker」，不挡着启用。装在别处的把那一处也写上，算同一个程序：`["keepassxc-cli", 'C:\Program Files\KeePassXC\keepassxc-cli.exe']`。
  - `kuai plugin check` 照字面看一遍 `.js`、`.py` 里用了什么，没声明的提醒一句，不算错。
- 各样的编号（`id`）只能用小写字母、数字、`-`、`_`。别处写成 `插件名/编号`。
- `name`、`name_en`、`icon`、`os`、`clients` 哪一种都能写。通知渠道、通知类型、触发器、任务种类、任务步骤、主机来源、密钥来源、shell 不分端，`clients` 写了不管。
- `os`、`clients` 对不上的不报错，只是看不到：`kuai plugin check`、`dev` 会写明。
- 图标只看形状，颜色照各端的界面来：单色、透明底，画布是正方形，四周留一点边，32 KB 以内。不是 SVG、文件不在的用默认的。
- 启用前的确认照清单逐样写明插件能做什么；这一版不认得的种类照样装得上，会写明「此版本不支持」。
- 给人看的字都有一个 `_en` 的：界面是英文时用它，不写用中文的。
- 写错的键不挡着装（给新版写的清单在旧版上还能用），`kuai plugin check` 会提出来。

### 发布

放进一个 git 仓库，推上去就能装：

- 只有一个插件：仓库的根上就是 `plugin.toml`，别人 `kuai plugin add <git 地址>`。
- 几个插件：做成[插件源](#插件源)，别人添加一次，以后在插件库里搜索、安装、更新。

两种都一样的：

- 装的、更新的都是默认分支最新的提交，不看标签、发行版：没写完的放在别的分支。
- 有没有新版看内容变没变（插件源里的只看它自己的目录），`version` 只给人看。
- 新版多要了权限，用的人更新后要重新确认才接着用；没多要的更新完照常用。
- 协议号要和 Kuai 的一样，不能同时支持几个：Kuai 换了协议号，插件要跟着出一版。清单里的新写法，旧版的 Kuai 忽略。

## 插件源

一个 git 仓库，`plugins/` 里一个目录一个插件：

```
plugins/
  hello/               和清单里的 name 一样
    plugin.toml
    main.js  kuai.js
    README.md          介绍，写给用的人看。不写大标题
    CHANGELOG.md       更新记录，新的在上
  another/
shots/
  hello/               配图，可以没有。见 docs/shots.md
README.md  LICENSE     别的随意
```

推上去就行，没有别的要登记、要生成：Kuai 读各个目录里的 `plugin.toml`、`README.md`、`CHANGELOG.md`，列在插件库里。

- 更新记录每版一节 `## 1.0.0 · 2026-12-22`，下面一条一行 `- `。最上面的版本要和清单的 `version` 一样。
- 截图放在 `shots/<插件名>/`，不放进插件的目录：写法见[配图](docs/shots.md)。
- 推之前核对整个仓库：`kuai plugin check .`，逐个核对 `plugins/`、`shots/` 里的。
- 写错的不列出来：没有 `plugin.toml`、清单读不了、名字和目录不一样。协议号和 Kuai 的不一样的列着，写明「需要新版 Kuai」或「不支持此版本的 Kuai」，装不了。
- 界面上照地址叫它 `用户/仓库`，仓库自己起不了名字。
- 私有仓库照[上面](#装启用选)说的写登录。

## 官方插件源

[kuai-plugins-official](https://github.com/finmoor/kuai-plugins-official)，Kuai 内置了它的地址。改里面的插件、想收进一个新的，到那个仓库提合并请求。

这个仓库的 `official/` 是它的子模块，测试用：`git submodule update --init` 取下来。改了 `sdk/` 里的，`cd plugins/official && node sync-sdk.js ../sdk` 换掉那边的几份，两边一起提交。
