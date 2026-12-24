# 触发器

叫定时任务运行。任务除了按时间，还能挂一个触发器：文件有改动、收到一个请求、构建失败……由插件盯着，到了就说一声。

用户在任务的编辑框里选触发器、填要填的。命令行：`kuai task add … --on <编号> --with 名称=值`，几个插件的编号重了写「插件名/编号」。

外挂插件：[`http-trigger`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/http-trigger)，收到一个 HTTP 请求就运行任务。随 Kuai 提供的「文件有改动」「远程仓库有新提交」在 [`triggers`](../builtin/triggers)。

## 清单

```toml
[[trigger]]
id = "http"                # 小写字母、数字、-、_
name = "收到 HTTP 请求"
name_en = "HTTP request"   # 界面是英文时用；不写用 name

[[trigger.field]]          # 每个任务要填的，写法见 settings.md
id = "path"
label = "路径"
label_en = "Path"
required = true
example = "deploy"

[[setting]]                # 口令是几个任务合用的，写成插件的设置
id = "token"
label = "口令"
label_en = "Token"
kind = "secret"
required = true

[[setting]]
id = "port"
label = "端口"
label_en = "Port"
kind = "number"
default = 8795
```

字段的 `kind` 不能是 `secret`：每个任务填的随任务发给各端。口令、令牌写成插件的[设置](settings.md)。

## 代码

```js main.js
const http = require("node:http");
const { fail, fired, serve, settings } = require("./kuai.js");

/** 盯着的：key → 路径 */
const watched = new Map();

const server = http.createServer((ask, reply) => {
  const keys = [...watched.keys()].filter((key) => ask.url === `/${watched.get(key)}`);
  const allowed = ask.headers.authorization === `Bearer ${settings.token}`;
  if (allowed) for (const key of keys) fired(key, `${ask.method} ${ask.url}`);
  reply.writeHead(!allowed ? 401 : keys.length ? 202 : 404).end();
});

/** 头一个任务来了才开端口。 */
const listen = () =>
  new Promise((resolve, reject) => {
    if (server.listening) return resolve();
    const failed = (err) => reject(fail(`无法使用端口 ${settings.port}：${err.code}`, { en: `Cannot use port ${settings.port}: ${err.code}` }));
    server.once("error", failed).listen(settings.port, "127.0.0.1", () => resolve(server.off("error", failed)));
  });

serve({
  async "trigger.watch"({ key, params }) {
    if (!settings.token) throw fail("请先在插件的设置中填写口令", { en: "Set the token in the plugin's settings first" });
    await listen();
    watched.set(key, params.path);
  },
  "trigger.unwatch"({ key }) {
    watched.delete(key);
    if (watched.size === 0) server.close();
  },
});
```

## 消息

### `trigger.watch`

有启用着的任务挂着它。一个任务一次。

```json
{"jsonrpc": "2.0", "id": 2, "method": "trigger.watch", "params": {
  "key": "task1797871210983",
  "trigger": "http",
  "params": {"path": "deploy"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {}}
```

- `key` 是哪一个任务，原样记着；`params` 是它填的，没填的给默认值。
- 回了 `{}` 就是盯上了。
- 盯哪些不用存盘：插件重起后 kuaid 把在用的重发一遍。要拿上次的比的（远程的提交号、文章列表），看到哪了自己写进[数据目录](protocol.md#起进程)，重起后接着比，停着那一阵的不会漏。
- 有任务挂着时，插件不会因为闲着被结束，不用写 `resident`；一个都没有时不会起它，端口、连接等到第一个 `trigger.watch` 再开。

### `trigger.unwatch`

不盯了：任务删了、暂停了、换了触发器。改了参数的先 `trigger.unwatch` 再 `trigger.watch`。存着的「看到哪了」跟着忘掉：再盯上从那时算起。

```json
{"jsonrpc": "2.0", "id": 3, "method": "trigger.unwatch", "params": {"key": "task1797871210983"}}
{"jsonrpc": "2.0", "id": 3, "result": {}}
```

### `trigger.fired`

插件发的通知：这个任务该运行了。

```json
{"jsonrpc": "2.0", "method": "trigger.fired", "params": {"key": "task1797871210983", "summary": "POST /deploy"}}
```

- `summary` 是一句原因，写进这次运行的记录，不要带口令。
- `at` 可以不写：最近一次改动的时刻，1970 年以来的毫秒。盯的东西任务自己也会改的（目录、数据库）要带上，不然自己叫自己：落在上一次运行期间的不再运行（任务设的是「同时运行」时，连着 10 次才停）。
- 任务照到点那样运行一次：「上次运行尚未结束时」怎么办、运行前检查都照任务的设定。
- 同一个任务至少隔 5 秒启动一次，这中间再叫的合成一次，原因用最后的。一直在变的（正在写的文件）等它停下来再报。
- kuaid 要停插件时关掉标准输入。还攒着的这时马上报，半秒内写出来的都收得到。

SDK：`kuai.fired(key, "POST /deploy")`，带时刻的 `kuai.fired(key, summary, at)`；还攒着的在 `serve` 的 `closing` 里报。

### `trigger.state`

插件发的通知：盯上以后又盯不了了（远程连不上、目录没了）。任务里写着原因，插件自己接着试；好了再发一次，不带 `error`。

```json
{"jsonrpc": "2.0", "method": "trigger.state", "params": {"key": "task1797871210983", "error": {
  "code": -32000,
  "message": "无法查询远程：Could not resolve host: git.example.com",
  "data": {"en": "Cannot query the remote: Could not resolve host: git.example.com"}
}}}
{"jsonrpc": "2.0", "method": "trigger.state", "params": {"key": "task1797871210983"}}
```

`error` 和请求报错一个写法。SDK 里是 `trouble(key, fail("…"))`、`trouble(key)`。

## 时限和出错

- 30 秒。
- 盯不了（路径不存在、端口被占）就让 `trigger.watch` 报错：`message` 显示在任务里（「未生效」），每 10 秒再交一次，好了自然就盯上。要连网才知道行不行的别在这里等，先回 `{}`，不行再发 `trigger.state`。

```json
{"jsonrpc": "2.0", "id": 4, "method": "trigger.watch", "params": {
  "key": "task1797871300125",
  "trigger": "http",
  "params": {"path": "build"}
}}
{"jsonrpc": "2.0", "id": 4, "error": {
  "code": -32000,
  "message": "端口 8795 已被占用",
  "data": {"en": "Port 8795 is in use"}
}}
```

自己开端口的只听 `127.0.0.1`，并且要口令：同一台主机上别的用户、网页里的脚本也连得到它。

## 调试

```sh
kuai plugin call . trigger.watch '{"key": "a", "trigger": "http", "params": {"path": "deploy"}}' --set token=k7Q2 --wait 60s   # 不装，盯一分钟
curl -X POST -H "Authorization: Bearer k7Q2" http://127.0.0.1:8795/deploy    # 在另一个终端里

kuai plugin dev .
kuai task triggers                       # 有哪些触发器、各要填什么
kuai plugin config http-trigger token    # 随后输入口令
kuai task add --name 部署 --repo - --command claude --prompt '拉取最新代码并部署' --on http --with path=deploy --enabled yes
kuai task show 部署                      # 没盯上的写着原因
kuai task runs 部署                      # 运行了没有、触发原因
kuai plugin log http-trigger -f          # 报了什么、收没收
```
