# 任务种类

定时任务到点了运行什么。Kuai 自带两种：发提示词给 AI 程序、运行一条命令；插件可以加别的：检查一个网址、备份数据库、同步目录。用户填几样东西就行，不用自己写命令。

插件只回答「运行什么命令」，运行、看输出、取消、超时、通知都由 Kuai 做，和命令一样。

命令行：`kuai task kinds` 列出有哪些，`kuai task add`、`kuai task set` 用 `--job` 指定。

外挂插件：[`http-check`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-check)，看一个网址通不通、返回的对不对。

## 清单

```toml
[[job]]
id = "url"                 # 小写字母、数字、-、_
name = "访问网址"
name_en = "Request a URL"  # 界面是英文时用；不写用 name

[[job.field]]              # 每个任务要填的，写法见 settings.md
id = "url"
label = "网址"
label_en = "URL"
required = true
example = "https://example.com/health"

[[job.field]]
id = "limit"
label = "时限（秒）"
label_en = "Time limit (seconds)"
kind = "number"
default = 10
```

字段的 `kind` 不能是 `secret`：每个任务填的随任务发给各端。口令、令牌写成插件的[设置](settings.md)。

## 代码

```js main.js
const { devNull } = require("node:os");
const { codes, fail, serve } = require("./kuai.js");

serve({
  "job.plan"({ values: { url, limit } }) {
    if (!/^https?:\/\//.test(url)) {
      throw fail(`网址应以 http:// 或 https:// 开头：${url}`, { code: codes.BAD_PARAMS, en: `The URL must start with http:// or https://: ${url}` });
    }
    return {
      argv: ["curl", "--fail", "--silent", "--show-error", "--location", "--max-time", String(limit), "--output", devNull, "--write-out", "%{http_code} in %{time_total} s\n", url],
    };
  },
});
```

## 消息

### `job.plan`

任务要运行了，运行什么。

```json
{"jsonrpc": "2.0", "id": 2, "method": "job.plan", "params": {
  "job": "url",
  "values": {"limit": 10, "url": "https://example.com/health"},
  "cwd": "/home/me/app",
  "task": {"id": "task1797871210001", "name": "首页"},
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "argv": ["curl", "--fail", "--silent", "--show-error", "https://example.com/health"],
  "env": {"NO_COLOR": "1"},
  "cwd": "/home/me/app"
}}
```

- `values` 是任务里填的，没填的给默认值。
- `cwd` 是在哪个目录里运行：仓库、新建的工作树，没有仓库的是任务自己的目录。
- `argv` 是程序和参数，在主机上的一个终端里直接运行，不经 shell：不用转义，`&&`、`|`、`$变量` 不起作用。程序没写目录的照用户登录 shell 的 `PATH` 找。要做得多的，写成插件目录里的一个脚本：`[process.execPath, path.join(__dirname, "check.js")]`。
- `env` 是另加的环境变量，`cwd` 是换个目录，都可以不写。
- 直接写字节的命令（`curl` 的 `--write-out`），给它写的字只用 ASCII：Windows 的终端照系统的代码页读，中文会成乱码。用 Node.js、Python 写的没有这个问题。
- 令牌、口令放 `env`，不放 `argv`：参数同一台主机上谁都看得到。

运行起来以后：

- 退出码 0 是成功，别的是失败。最后一行输出是这次运行的结果，写在列表和通知里，所以原因放在最后一行。
- 用户可以随时打开它的终端看，也可以结束它。
- 它和问它的那个插件没有关系了：插件退出、更新不影响正在运行的。常驻进程升级时照常运行；主机重启、常驻进程被结束的记成「中断」，不自动重新运行。

## 时限和出错

60 秒。这里只回运行什么，费时间的放到命令里做。

报错就是这次启动失败，`message` 写在运行记录里：

```json
{"jsonrpc": "2.0", "id": 3, "method": "job.plan", "params": {
  "job": "url",
  "values": {"limit": 10, "url": "example.com"},
  "cwd": "/home/me/app",
  "task": {"id": "task1797871210001", "name": "首页"},
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 3, "error": {
  "code": -32602,
  "message": "网址应以 http:// 或 https:// 开头：example.com",
  "data": {"en": "The URL must start with http:// or https://: example.com"}
}}
```

没人在场：`by` 里没有 `ask`，不能问人。

## 调试

```sh
kuai plugin call . job.plan '{"job": "url", "values": {"url": "https://example.com", "limit": 10}, "cwd": "/home/me", "task": {"id": "t1", "name": "首页"}}'
kuai plugin dev .
kuai task kinds                                      # 有哪些种类、各要填什么
kuai task add --name 首页 --job "http-check/http url=https://example.com" --schedule hourly --enabled yes
kuai task run 首页 --wait                             # 立即运行，失败的退出码是 1
kuai task runs 首页
```
