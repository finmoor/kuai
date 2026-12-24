# 密钥来源

从密码管理器、公司的密钥服务里取密码。用户填密码的地方（SSH 主机的密码和私钥口令、[连接方式](connect.md)和插件设置里的密码）可以不填密码，写成引用：哪个来源、哪一条。Kuai 只存引用，要用时才取，内存里留到连接断开，不写进文件和日志。

命令行：`kuai plugin secrets` 列出有哪些来源、来源里有哪些条目，`kuai ssh secret set`、`kuai host secret set` 用 `--from`、`--name` 指定。

外挂插件：[`keepassxc`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/keepassxc)，KeePassXC 的数据库；[`onepassword`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/onepassword)，1Password。

## 清单

```toml
[[secret]]
id = "db"                  # 小写字母、数字、-、_
name = "KeePassXC"
os = ["windows", "linux"]  # 哪几种系统的主机上有，不写是都有

[[setting]]                # 要用户填的（库在哪、令牌）写成插件的设置，见 settings.md
id = "file"
label = "数据库"
required = true
```

- 可带 `name_en`（界面是英文时用）。
- 引用存成 `{"from": "keepassxc/db", "name": "servers/web"}`，跟着名单到别的主机，取的时候在建立连接的那一台上取。所以 `id` 和条目的 `name` 定了就不要改。
- 插件自己的设置里的密码不能写成引用。

## 代码

用 KeePassXC 自带的命令行取，主密码只问一次：

```js main.js
const { askUser, codes, fail, run, serve, settings } = require("./kuai.js");

/** 主密码，留到插件退出 */
let key;

async function cli([what, ...rest], { by, signal }) {
  if (key === undefined) {
    if (!by.ask) throw fail("数据库未解锁", { code: codes.LOCKED, en: "The database is locked" });
    const field = { id: "key", label: "主密码", label_en: "Database password", kind: "secret", required: true };
    ({ key } = await askUser(by, { title: "解锁 KeePassXC", fields: [field] }));
  }
  const args = [what, "-q", settings.file, ...rest];
  const { code, stdout } = await run("keepassxc-cli", args, { input: `${key}\n`, signal });
  if (code === 0) return stdout;
  // 分不清是主密码不对还是没有这一条：下次重新问
  key = undefined;
  throw fail("主密码不正确，或没有这一条", { en: "Incorrect password, or no such item" });
}

serve({
  "secret.get": async ({ name, by }, { signal }) => {
    const out = await cli(["show", name, "-a", "Password"], { by, signal });
    return { value: out.replace(/\r?\n$/, "") };
  },
  "secret.list": async ({ query, by }, { signal }) => {
    const out = await cli(["ls", "-R", "-f"], { by, signal });
    const names = out.split(/\r?\n/).filter((line) => line && !line.endsWith("/") && line.includes(query));
    const item = (name) => ({ name, label: name.split("/").at(-1), detail: name.split("/").slice(0, -1).join("/") });
    return { items: names.slice(0, 1000).map(item) };
  },
});
```

## 消息

### `secret.get`

取一条。登录到那一步时才问，每条一次：同一个客户端再连，用上次登录成功的那个；登录被拒绝就重新取。

```json
{"jsonrpc": "2.0", "id": 2, "method": "secret.get", "params": {
  "secret": "db",
  "name": "servers/web",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"value": "k7Q2…"}}
```

- `name` 是引用里写的那一条，可能是用户手写的，不一定在 `secret.list` 里。
- `value` 原样交给对方：去掉命令行工具多写的那个换行，别的空白留着。空的当没有密码。
- 要解锁的，有 `by.ask` 就用 [`host.ask`](protocol.md#hostask) 问主密码，解锁后自己记着，不要每条问一遍。几条一起要时只问一次。
- 没有 `by.ask` 的是没人在场（自动重新连接、发通知、定时任务）。还锁着就回 `-32011`，不要等，也不要弹出别的程序来等人确认。
- 主密码、令牌经标准输入或环境变量交给别的程序，不要写进命令行参数：别的用户看得到。

### `secret.list`

有哪些条目，用户挑的时候问。

```json
{"jsonrpc": "2.0", "id": 3, "method": "secret.list", "params": {
  "secret": "db",
  "query": "web",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"items": [
  {"name": "servers/web", "label": "web", "detail": "servers"}
]}}
```

- `query` 是他打的字，空的是全部。照它筛好再回，最多 1000 条。他打一个字问一次，列一遍很慢的自己留一会儿。
- `name` 写进引用，要能认准一条：重名的用编号。`label` 是给人看的名字，不写就是 `name`；`detail` 是后面的小字，如用户名、在哪个库。
- 不要带密码。

## 时限和出错

都是 120 秒，等用户填主密码的时间不算。

```json
{"jsonrpc": "2.0", "id": 4, "method": "secret.get", "params": {"secret": "db", "name": "servers/web", "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 4, "error": {"code": -32011, "message": "数据库未解锁", "data": {"en": "The database is locked"}}}
```

| 码 | 用户看到的 |
|---|---|
| `-32011` | 需要解锁「KeePassXC」。发通知遇到它不再重试 |
| `-32012` | 无法从「KeePassXC」获取密码，后面是 `message`。没有这一条时用 |
| `-32004` | 同上。还没登录密码管理器时用 |

取不到时连接失败，不改问用户密码。

## 调试

```sh
kuai plugin call . secret.get '{"secret": "db", "name": "servers/web"}' --set file=/home/me/a.kdbx   # 不装，直接取一条
kuai plugin dev .
kuai plugin config keepassxc file=/home/me/a.kdbx
kuai plugin secrets                                # 有哪些来源
kuai plugin secrets keepassxc/db web               # 来源里匹配 web 的条目
kuai ssh secret set web --from keepassxc/db --name servers/web
kuai ssh host test web                             # 真的取一次
kuai plugin log keepassxc -f                       # secret.get 的回答里，密码写成 ***
```

插件设置、连接方式里的密码在命令行上写成 JSON：`kuai plugin config my-plugin 'token={"from":"keepassxc/db","name":"api"}'`。
