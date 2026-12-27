# 额度

一家程序的订阅用了百分之多少、什么时候重置。显示在左栏底部、对话的输入框上方，也用来在额度用完、重置以后自动继续对话。

外挂插件：[`opencode-budget`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/opencode-budget)，OpenCode 本月的花费占预算的百分之几。只做这一组，会话、画面照旧由随 Kuai 提供的插件做。

## 清单

```toml
[agent]
for = "opencode"

[[agent.group]]
id = "quota"
features = [{ id = "quota" }]

[[setting]]
id = "budget"
label = "每月预算（美元）"
label_en = "Monthly budget (US$)"
kind = "number"
required = true
```

| 功能点 | 做什么 |
|---|---|
| `quota` | 查额度 |
| `quota.reset` | 用掉一张重置卡。没有这回事的、只能在程序里用的不写 |

同一家程序的几个组可以由不同的插件做；已经有插件做的，用 `kuai plugin use opencode opencode-budget --group quota` 指定。

## 代码

花费是 OpenCode 自己记的，向它在本机的后台服务要：

```js main.js
const fs = require("node:fs/promises");
const path = require("node:path");
const { codes, fail, fetch, serve, settings } = require("./kuai.js");

/** 后台服务的地址和密码，它写在状态目录里。 */
async function service(home) {
  const state = process.env.XDG_STATE_HOME || path.join(home, ".local", "state");
  try {
    return JSON.parse(await fs.readFile(path.join(state, "opencode", "service.json"), "utf8"));
  } catch {
    throw fail("OpenCode 的后台服务未在运行", { en: "The OpenCode service is not running" });
  }
}

serve({
  async quota({ ctx }, { signal }) {
    const { budget } = settings;
    if (!(budget > 0)) throw fail("请在插件的设置中填写每月预算", { en: "Set the monthly budget in the plugin settings" });

    const { url, password } = await service(ctx.home);
    const now = new Date();
    const [from, to] = [0, 1].map((next) => new Date(now.getFullYear(), now.getMonth() + next, 1).getTime());
    const reply = await fetch(new URL(`/api/experimental/session/stats?from=${from}&tools=none`, url), {
      headers: { Authorization: `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}` },
      signal,
    });
    const cost = (await reply.json()).data?.cost;
    if (typeof cost !== "number") throw fail("OpenCode 未返回花费", { code: codes.UNEXPECTED, en: "OpenCode did not report its spending" });

    return {
      plan: `$${cost.toFixed(2)} / $${budget}`,
      windows: [{ span: "30d", used: Math.min(100, Math.ceil((cost / budget) * 100)), resets: to / 1000, minutes: (to - from) / 60_000 }],
    };
  },
});
```

## 消息

### `quota`

按登录问：用不同配置目录的几个预设是几个登录，同一个登录只问一次。结果存 5 分钟；没查成的 1 分钟以后再试，界面上留着上次的，带上原因。用户改了插件的设置，下次显示时重新查。

```json
{"jsonrpc": "2.0", "id": 2, "method": "quota", "params": {
  "ctx": {
    "os": "linux",
    "home": "/home/me",
    "cwd": "/home/me",
    "program": "opencode",
    "argv": [],
    "command": "opencode",
    "user": {"root": false}
  }
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "plan": "$12.34 / $50",
  "windows": [{"span": "30d", "used": 25, "resets": 1798732800, "minutes": 44640}]
}}
```

`ctx.command` 是预设的命令，要起程序去问的照它起（空的用程序的名字）；预设填的配置目录在 `ctx.env` 里。

有几档的都给。订阅的 5 小时、每周两档，其中一档只算某个模型：

```json
{"jsonrpc": "2.0", "id": 3, "method": "quota", "params": {
  "ctx": {
    "os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "pi-agent/pi",
    "argv": [], "command": "PI_CODING_AGENT_DIR=~/.pi-work pi", "env": {"PI_CODING_AGENT_DIR": "/home/me/.pi-work"},
    "user": {"root": false}
  }
}}
{"jsonrpc": "2.0", "id": 3, "result": {
  "identity": "org-7f3a",
  "plan": "Max",
  "windows": [
    {"span": "5h", "used": 40, "resets": 1797886800, "minutes": 300},
    {"span": "7d", "used": 63, "resets": 1798300800, "minutes": 10080},
    {"span": "7d", "scope": "Big", "used": 12, "resets": 1798300800, "minutes": 10080}
  ],
  "extra_usage": true,
  "extra_spent": "$3.20 / $50.00",
  "resets_left": 2,
  "resets_until": 1798732800
}}
```

| | |
|---|---|
| `windows` | 一档一项，先后不拘，显示时短的在前 |
| `span` | 这一档多长：`5h`、`7d`、`1d`、`30d`（一个月），别的写分钟数 `90m` |
| `used` | 用了百分之多少，0～100 的整数 |
| `resets` | 什么时候重置（1970 年以来的**秒**数），不知道不写 |
| `minutes` | 这一档多少分钟，用来画「匀速用到现在该在哪」；不知道写 0 |
| `scope` | 只算某个模型的，写它的名字 |
| `plan` | 订阅的名字，写在程序后面 |
| `identity` | 认同一个订阅用的（组织、账号的编号）：几个登录写的一样，合成一项。不发给客户端 |
| `extra_usage` | 用完以后能不能接着用、另外计费；不知道不写。关着的不显示用了多少 |
| `extra_left` | 额外用量还剩多少，写成给人看的（`15,765`、`$12.30`） |
| `extra_spent` | 额外用量用了多少，有上限的带上限。和 `extra_left` 写一个 |
| `resets_left` | 有几张重置卡（用掉一张，各档马上重置）；没有这回事不写，有这回事、没有卡写 0 |
| `resets_until` | 最早到期的那张什么时候到期（**秒**数） |
| `resets_command` | 重置卡只能在会话里用的，发什么命令（`/limit-reset`）。能做 `quota.reset` 的不写 |

### `quota.reset`

用户点了「使用」、确认以后才来。`id` 是这一次的编号：没等到回答再问一次时是同一个，服务端认得的照原样交上去，不会用掉两张。做完 kuaid 重新问一次 `quota`。

```json
{"jsonrpc": "2.0", "id": 5, "method": "quota.reset", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "acme", "argv": [], "command": "acme", "user": {"root": false}},
  "id": "7357197f-e2fe-4e0c-bb3f-774f3bc43cbb"
}}
{"jsonrpc": "2.0", "id": 5, "result": {"done": true}}
```

没用成、卡还在的回 `done: false`，`note` 写原因（各档还没用过、没有卡了），界面上照着显示。不知道用没用成的按出错回。

## 时限和出错

- 都是 100 秒。起程序去问的，收到取消要把它结束（见 [protocol.md](protocol.md#取消)）。
- 没登录回 `-32004`；回答不是预期的样子回 `-32002`；别的原因写在 `message` 里，界面上照着显示。

```json
{"jsonrpc": "2.0", "id": 4, "method": "quota", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me", "program": "opencode", "argv": [], "command": "opencode", "user": {"root": false}}
}}
{"jsonrpc": "2.0", "id": 4, "error": {"code": -32000, "message": "OpenCode 的后台服务未在运行", "data": {"en": "The OpenCode service is not running"}}}
```

读登录凭据的插件，不要把它写进日志、数据目录。

起程序去问的，不要让它加载 MCP、插件：几分钟问一次，MCP 拉起的后台服务会随它一起结束，正在用这个服务的其他会话就断开了。程序没有这样的开关时，给它一个空的配置目录。

## 调试

```sh
kuai plugin call . quota '{"ctx": {"os": "linux", "home": "/home/me"}}' --set budget=50
kuai plugin dev .
kuai plugin config opencode-budget budget=50
kuai plugin use opencode opencode-budget --group quota
kuai quota --provider opencode --refresh     # 不用存着的，马上问一次
kuai plugin log opencode-budget -f
```
