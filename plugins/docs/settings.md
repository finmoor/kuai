# 设置

要人填的几样（令牌、地址、预算）写在清单里，各端照着画表单，kuaid 存值、查值，插件起来时拿到。

填的地方：「管理此主机」的「插件」页，手机在主机页的「插件」里。命令行：`kuai plugin config <插件名>` 看，`kuai plugin config <插件名> 名称=值…` 填。

外挂插件：[`opencode-budget`](../extra/opencode-budget) 要填每月预算，[`http-trigger`](../extra/http-trigger) 要填口令，[`disk-watch`](../extra/disk-watch)、[`permalink`](../extra/permalink) 都有默认值，不填也能用。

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

[[setting]]
id = "server"
label = "服务器"
example = "https://git.example.com"    # 空框里的示例，不是默认值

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
```

| `kind` | 插件拿到的 |
|---|---|
| `text`（不写就是它） | 一段字 |
| `secret` | 一段字。密码、令牌用它：存在只有自己能读的文件里，存下后各端只看得到「已填」；不能写 `default` |
| `bool` | `true`、`false` |
| `choice` | `options` 里的一个 |
| `number` | 数 |

通知渠道每个去处要填的（`[[notify.field]]`，见 [notify.md](notify.md)）、触发器每个任务要填的（`[[trigger.field]]`，见 [trigger.md](trigger.md)）是同一种写法。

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

## 时限和出错

- `required` 的没填、值的类型不对、不在选项里的，保存时 kuaid 就挡下了。
- 「必填」只在保存时查：刚启用、还没打开过设置的插件照样会起来，要用的那一项没有就在用到时报错，写明去哪填。

```js
if (!settings.token) {
  throw fail("请先在插件的设置中填写口令", { en: "Set the token in the plugin's settings first" });
}
```

## 调试

```sh
kuai plugin config http-trigger                          # 各项和现在的值，密码类的只写「已填」
kuai plugin config http-trigger token=k7Q2 port=8800     # 只写要改的，没提到的照旧
kuai plugin config http-trigger --json
```
