# 设置

要人填的几样（令牌、地址、预算）写在清单里，各端照着画表单，kuaid 存值、查值，插件起来时拿到。

填的地方：「设置」的「插件」页，手机在主机页的「插件」里。命令行用 `kuai plugin config`，见[调试](#调试)。

外挂插件：[`opencode-budget`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/opencode-budget) 要填每月预算，[`http-trigger`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-trigger) 要填口令，[`disk-watch`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/disk-watch)、[`permalink`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/permalink) 都有默认值，不填也能用。

## 清单

```toml
[[setting]]
id = "token"               # 字母、数字、-、_
label = "口令"
label_en = "Token"         # 界面是英文时用；不写用 label，两样都不写用 id
kind = "secret"
required = true
hint = "请求须带请求头 Authorization: Bearer <口令>"    # 框下面的一句说明
hint_en = "Requests must send the header Authorization: Bearer <token>"

[[setting]]
id = "port"
label = "端口"
kind = "number"
default = 8795
min = 1                    # 数的范围，两头都算在内；可以只写一头
max = 65535

[[setting]]
id = "server"
label = "服务器"
example = "https://git.example.com"    # 空框里的示例，不是默认值
endpoint = true            # 决定连到哪：改了它，存着的密码要重填，见下面

[[setting]]
id = "repo"
label = "本地仓库"
example = "~/work/site"
local = true               # 各台主机各填各的，见下面

[[setting]]
id = "flavor"
label = "托管平台"
kind = "choice"
options = ["auto", "github", "gitlab"]           # 插件拿到的值
option_names = ["自动", "GitHub", "GitLab"]      # 给人看的名字，和 options 一一对应；不写就是值本身
option_names_en = ["Automatic", "GitHub", "GitLab"]
default = "auto"

[[setting]]
id = "quiet"
label = "只在出错时提示"
kind = "bool"
advanced = true            # 不常用的：收进「高级选项」

[[setting]]
id = "footer"
label = "结尾附上的说明"
multiline = true           # 能写几行。只用在没写 source 的 text 上

[[setting]]
id = "project"
label = "项目"
source = true              # 有哪些可选由插件给，见 field.options；也能手填。只用在 text 上
```

| `kind` | 插件拿到的 |
|---|---|
| `text`（不写就是它） | 一段字 |
| `secret` | 一段字。密码、令牌用它：Windows 上存在凭据管理器里，别的系统上存在只有自己能读的文件里，存下后各端只看得到「已填」；不能写 `default` |
| `bool` | `true`、`false` |
| `choice` | `options` 里的一个 |
| `number` | 数，整数和小数都收；要整数的自己核对 |

**有密码、又能改地址的，地址那一格写上 `endpoint = true`。** 密码跟着填它时的地址走：地址改了，存着的不再交给插件，保存时要求重填。不写的话，别人改一下地址，就能让插件把存着的密码发到那里去。

**主机上的路径、会运行的命令写上 `local = true`。** 插件和它的设置由用户的几台主机共用，路径在另一台上多半没有。写了的一台一格：设置里每台主机一行，在哪台上都填得了各台的，插件只拿到自己这台的。密码类的例外：只存在填它的那台上，在那台上填。不能和 `endpoint` 一起写；只用在 `[[setting]]` 上，别处的字段不看。

密码类的也可以填成引用，要用时从密码管理器取，见[密钥来源](secret.md)。插件不用管：拿到的 `settings`、`values` 里已经换成密码；取不到的，要起它、要做的那件事报错。自己提供密钥来源的插件不行。

别处要填的是同一种写法：

| | |
|---|---|
| `[[notify.field]]` | 通知渠道的每个去处，见 [notify.md](notify.md) |
| `[[connect.field]]` | 「远程」页的主机，见 [connect.md](connect.md) |
| `[[trigger.field]]` | 触发器的每个任务，见 [trigger.md](trigger.md)。不能有密码类的 |
| `[[job.field]]` | 任务种类的每个任务，见 [job.md](job.md)。不能有密码类的 |
| `[[step.field]]` | 任务步骤的每一处，见 [step.md](step.md)。不能有密码类的 |
| `[[runner.field]]` | 运行环境的每个预设，见 [runner.md](runner.md)。不能有密码类的 |
| `[[hosts.field]]` | 主机来源，见 [hosts.md](hosts.md) |
| `[[reach.field]]` | 接入方式的每台主机，见 [reach.md](reach.md)。不能有密码类的 |
| `[[forge.field]]` | 托管平台的每个主机名，见 [forge.md](forge.md) |

## 代码

填的在 `settings` 里，直接用。`source = true` 的字段才要写 `field.options`：

```js main.js
const { fail, fetch, serve } = require("./kuai.js");

serve({
  // 「项目」这一格有哪些可选：向填的那台 GitLab 要
  async "field.options"({ values: { server, token }, query }, { signal }) {
    if (!server) throw fail("请先填写服务器", { en: "Fill in the server first" });
    const url = new URL(`/api/v4/projects?membership=true&search=${encodeURIComponent(query)}`, server);
    const reply = await fetch(url, { headers: { "PRIVATE-TOKEN": token ?? "" }, signal });
    if (!reply.ok) throw fail(`服务器拒绝了请求：HTTP ${reply.status}`, { en: `The server refused: HTTP ${reply.status}` });
    const projects = await reply.json();
    return { options: projects.map(({ id, path_with_namespace }) => ({ value: String(id), text: path_with_namespace })) };
  },
});
```

## 消息

### `initialize`

设置随握手给，在 `settings` 里：

```json
{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
  "protocol": 4,
  "kuaid": "2.24.0",
  "os": "linux",
  "settings": {"token": "k7Q2…", "port": 8795.0, "flavor": "auto"}
}}
{"jsonrpc": "2.0", "id": 1, "result": {"protocol": 4}}
```

- 没填的给清单里的 `default`；没填、也没写默认值的不出现。没有设置的插件没有 `settings`。
- 数在 JSON 里可能写成 `8795.0`，照数读。
- 改了设置，kuaid 结束这个进程，下次用到时带着新的起。插件不用管「改了怎么办」。

SDK 里是 `kuai.settings`，握手时填好：`kuai.settings.token`。

### `field.options`

写了 `source = true` 的字段，用户点开、打字时问有哪些可选。

```json
{"jsonrpc": "2.0", "id": 2, "method": "field.options", "params": {
  "for": "setting",
  "field": "project",
  "values": {"token": "k7Q2…", "port": 8795.0, "server": "https://git.example.com", "flavor": "auto"},
  "query": "app",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"options": [
  {"value": "42", "text": "acme/app", "detail": "上次更新：昨天"},
  {"value": "57", "text": "acme/app-docs"}
]}}
```

- `for` 是哪一样东西的字段：插件自己的设置是 `setting`，别的写成 `种类/编号`，如 `notify/ntfy`。
- `values` 是别的格现在填着的，密码类存过的也在（`endpoint` 的那一格和存的时候不一样了就不在）。
- `query` 是已经打的字，空的是全部。照它筛好再回，最多 1000 个。
- `value` 是存下的值；`text` 是给人看的名字，不写就是值本身；`detail` 是名字后面的一句，可以没有。

## 时限和出错

- `field.options` 10 秒。报错时那一格照样能手填，原因写在下面。
- `required` 的没填、值的类型不对、不在选项里的，保存时 kuaid 就挡下了。
- 「必填」只在保存时查：刚启用、还没打开过设置的插件照样会起来，要用的那一项没有就在用到时报错，写明去哪填。

```js
if (!settings.token) {
  throw fail("请先在插件的设置中填写口令", { en: "Set the token in the plugin's settings first" });
}
```

## 调试

```sh
kuai plugin call . field.options '{"for": "setting", "field": "project", "values": {"server": "https://gitlab.com"}, "query": "app"}'
kuai plugin config http-trigger                # 各项和现在的值，密码类的只写「已填」
kuai plugin config http-trigger port=8800      # 只写要改的，没提到的照旧
kuai plugin config http-trigger token          # 密码类的只写名称：在终端里问，输入不显示；不在终端里时从标准输入读一行
kuai plugin config http-trigger port= token=   # 等号后面空着是清掉
kuai plugin config http-trigger --json
kuai plugin options my-plugin setting project app    # 问 project 这一格有哪些可选；别的格照存着的
kuai plugin options my-plugin setting project --with server=https://gitlab.example.com   # 换个值再问
```

密码不要写成 `token=…`：会留在 shell 的历史里，运行时别的用户也看得到。
