# 连接方式

「远程」页里不用 SSH 的主机：Telnet、FTP、VNC、容器里的 shell、各家自己的远程登录工具。插件只管连上，终端、文件、列表、分组、备注、各台主机之间的同步都是 Kuai 的，和 SSH 主机放在一起。

命令行：`kuai plugin connects` 列出有哪些，`kuai ssh host add`、`kuai ssh host set` 用 `--connect` 指定，`kuai ssh connect` 打开终端、网页，`kuai ssh file` 传文件。自动列出一批用[主机来源](hosts.md)，那边的一条带上 `connect` 就行。

外挂插件：[`telnet`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/telnet)，连接 Telnet 设备；[`docker-shell`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-shell)，打开容器的 shell，不在里面安装 Kuai；[`ftp`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/ftp)，FTP 服务器上的文件；[`vnc`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/vnc)，VNC 远程桌面；[`rdp`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/rdp)，Windows 远程桌面。要在里面安装 Kuai、用全部功能的是[接入方式](reach.md)。

## 清单

```toml
[[connect]]
id = "telnet"              # 小写字母、数字、-、_
name = "Telnet"
name_en = "Telnet"         # 界面是英文时用，不写用 name
icon = "icon.svg"
os = ["windows", "linux"]  # 哪几种系统的主机上有，不写是都有
views = ["terminal"]       # 能怎么看：terminal 终端、files 文件、web 网页（画面）。可以写几种，头一种是默认
names = {terminal = "控制台"}        # 视图的名字，不写是「终端」「文件」「网页」
names_en = {terminal = "Console"}
address = "{host}:{port}"  # 列表里写的地址：{字段的编号}
tunnel = ["host", "port"]  # 能经跳板机连：主机、端口是哪两个字段。不写是不能

[[connect.field]]          # 每台主机要填的，写法见 settings.md
id = "host"
label = "地址"
label_en = "Address"
example = "10.0.0.5"
required = true
endpoint = true            # 决定连到哪：改了它，存着的密码要重填

[[connect.field]]
id = "port"
label = "端口"
label_en = "Port"
kind = "number"
min = 1
max = 65535
endpoint = true

[[connect.field]]
id = "password"
label = "密码"
label_en = "Password"
kind = "secret"
```

- `address` 没填的那一格连同它前面的标点一起去掉：上面没填端口时是 `10.0.0.5`。不写 `address` 的把填了的连着写。有默认值的照填的写，不代默认值。不能写密码。
- 写了 `tunnel` 的能选跳板机，见[经跳板机](#经跳板机)。两个字段都要有值，端口给个默认值。
- 填的跟着主机名单走，各端都看得到，也同步到别的主机。密码类的（`kind = "secret"`）另存，和 SSH 密码一起同步。
- 决定连到哪的几格写 `endpoint = true`，也都要写进 `address`：改了它们，保存时要求重填密码。一格都没写的，`address` 里哪一格变了都不再用存着的密码，也不提示。
- 密码类的不要写 `required`：用户不想存的，连接时用 [`host.ask`](protocol.md#hostask) 问他。
- 没装这个插件的主机上照样列着、能改分组和备注，连接时提示「需要插件「telnet」」。所以 `id` 和字段的编号定了就不要改。

## 代码

终端视图。收发原样转，没管 Telnet 的协商和密码，全的见 `telnet`。[文件](#文件视图)、[网页](#网页视图)两种在后面。

```js main.js
const net = require("node:net");
const { fail, serve } = require("./kuai.js");

/** 在用户的终端里运行的那个程序：这个文件自己，带着环境变量 TARGET 起的。 */
function client({ host, port }) {
  const socket = net.connect(port, host, () => {
    process.stdout.write(`已连接 ${host}\r\n`);
    process.stdin.setRawMode?.(true);
    process.stdin.pipe(socket).pipe(process.stdout);
  });
  socket.on("error", (err) => {
    console.error(err.message);
    process.exit(1);
  });
  socket.on("close", () => process.exit(0));
}

/** 连一下就断开。 */
const reach = ({ host, port = 23 }) =>
  new Promise((resolve, reject) => {
    const socket = net.connect(port, host, () => resolve(void socket.destroy()));
    socket.on("error", (err) => reject(fail(`无法连接：${err.code}`, { en: `Cannot connect: ${err.code}` })));
  });

if (process.env.TARGET) {
  client(JSON.parse(process.env.TARGET));
} else {
  serve({
    "connect.test": ({ values }) => reach(values),
    // 要去连的放在上面那个程序里，这里只回怎么起它
    "connect.open": ({ values: { host, port = 23 } }) => ({
      terminal: { argv: [process.execPath, __filename], env: { TARGET: JSON.stringify({ host, port }) } },
    }),
  });
}
```

## 消息

### `connect.test`

连得上吗。`kuai ssh host test` 和表单的「测试连接」用。可以不做：那里写「此连接方式不支持测试连接」。

```json
{"jsonrpc": "2.0", "id": 2, "method": "connect.test", "params": {
  "connect": "telnet",
  "values": {"host": "10.0.0.5", "port": 23, "password": "…"},
  "address": "10.0.0.5:23",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"message": "SW-3F-01"}}
```

- `connect` 是清单里的编号；`values` 是这台主机填的，密码也在，没填的给默认值。
- `address` 是列表里写的地址。说给用户看的、按服务器记东西的（公钥、登录信息）用它，不用 `values` 里的：经跳板机时那里是本机。
- `message` 写连到的是什么（版本、欢迎词的第一行），可以没有。连不上就报错。
- 只看一眼：不要改对方的东西，连上就断开。

### `connect.open`

打开。每开一个终端发一次；另两种见[文件视图](#文件视图)、[网页视图](#网页视图)。

```json
{"jsonrpc": "2.0", "id": 3, "method": "connect.open", "params": {
  "key": "c-7f3a",
  "connect": "telnet",
  "values": {"host": "10.0.0.5", "port": 23, "password": "…"},
  "address": "10.0.0.5:23",
  "view": "terminal",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"terminal": {
  "argv": ["node", "/home/me/.kuai/plugins/telnet/client.js"],
  "env": {"TELNET_CONFIG": "{\"host\":\"10.0.0.5\",\"port\":23}"},
  "cwd": ""
}}}
```

- `key` 是这一次打开的编号；`view` 是要哪一种视图。
- 要的是哪种视图就回哪一样：`terminal`、`files` 或 `web`。
- `terminal`：kuaid 在伪终端里运行 `argv`，它的输入输出就是用户看到的终端。程序照插件的 PATH 找，也可以给完整路径；用 Node.js 写的给 `process.execPath`。`env` 是另加的环境变量，`cwd` 不写是用户主目录。
- 密码放 `env`，不要放 `argv`：同一台主机上谁都看得到别人的命令行。

`argv` 那个程序要做到：

- 连上以后再往标准输出写。第一段输出到了就算连上，在那之前用户看到的是「正在连接」。对方不先说话的，自己写一句「已连接 …」。
- 连不上、断了：原因写标准错误，退出码不是 0。标准错误不进终端，最后三行给用户看。只写为什么，前面的「无法连接」「连接已断开」由 Kuai 写。
- 正常结束的退出码是 0。
- 窗口大小变了照终端的规矩知道：Linux 是 `SIGWINCH`，Node.js 是 `process.stdout` 的 `resize`。

### `connect.close`

通知。终端关了、程序退出了；文件 3 分钟没人看；网页关了。插件自己为这一次开的（本机的服务、临时文件）收掉。没等到 `connect.open` 的回答就不连了的，打开成了也会发。

```json
{"jsonrpc": "2.0", "method": "connect.close", "params": {"key": "c-7f3a"}}
```

插件更新、停用、自己退出时不发。开着的终端不受影响：里面的程序是单独的进程；文件下次用时重新 `connect.open`；网页马上重新打开，见[网页视图](#网页视图)。

### 文件视图

`views` 里写了 `files` 的，「远程」页的「文件」、`kuai ssh file` 能打开。`connect.open` 的 `view` 是 `files`，连上、登录好再回：

```json
{"jsonrpc": "2.0", "id": 5, "method": "connect.open", "params": {
  "key": "c-7f3c",
  "connect": "ftp",
  "values": {"host": "ftp.example.com", "user": "ops", "password": "…", "tls": "auto"},
  "address": "ftp.example.com",
  "view": "files",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 5, "result": {"files": {"root": "/home/ops", "can": ["write", "mkdir", "rename", "remove"]}}}
```

- `root` 是从哪个目录看起，不写是 `/`；路径里的 `~` 也是它。`can` 是能做哪几样：`write`、`mkdir`、`rename`、`remove`、`chmod`，没写的界面上不能点，命令行回「主机不支持此操作」。
- 后面的 `files.list`、`files.stat`、`files.get`、`files.put` 这些用同一个 `key`，不再发 `files.open`。收发见[文件系统](files.md#消息)。
- 一个 `key` 上一次只来一件事，做完才来下一件。同时传几个文件的，会开几个 `key`。
- 断了由插件自己重连，接着做没做完的那一件。重连时问不到用户了：问来的密码先记在内存里。
- 一连好就回：清单、大小留给 `files.list`。

最小的一个，把主机上的一个目录当远程的看：

```toml
[[connect]]
id = "dir"
name = "目录"
views = ["files"]

[[connect.field]]
id = "dir"
label = "目录"
required = true
```

```js main.js
const fs = require("node:fs/promises");
const path = require("node:path");
const { codes, fail, serve } = require("./kuai.js");

const roots = new Map();
const at = (key, where) => path.join(roots.get(key), where);
const entry = async (file) => {
  const found = await fs.stat(file).catch(() => { throw fail("不存在", { code: codes.MISSING, en: "Not found" }); });
  return { name: path.basename(file), dir: found.isDirectory(), size: found.size, mtime: Math.round(found.mtimeMs) };
};

serve({
  "connect.test": async ({ values }) => ({ message: (await entry(values.dir)).name }),
  "connect.open": ({ key, values }) => (roots.set(key, values.dir), { files: { root: "/", can: ["write"] } }),
  "files.stat": ({ key, path: where }) => entry(at(key, where)),
  "files.list": async ({ key, path: where }) => {
    const names = await fs.readdir(at(key, where));
    return { entries: await Promise.all(names.map((name) => entry(path.join(at(key, where), name)))) };
  },
  "files.get": async ({ key, path: where, to }) => void (await fs.copyFile(at(key, where), to)),
  "files.put": async ({ key, path: where, from }) => void (await fs.copyFile(from, at(key, where))),
}, { on: { "connect.close": ({ key }) => roots.delete(key) } });
```

### 网页视图

`views` 里写了 `web` 的，画面由插件自己的网页画：远程桌面、设备的控制台。`connect.open` 的 `view` 是 `web`，回网页开在哪，写法见[给一个网页](protocol.md#给一个网页)：

```json
{"jsonrpc": "2.0", "id": 6, "method": "connect.open", "params": {
  "key": "c-7f3d",
  "connect": "vnc",
  "values": {"host": "10.0.0.8", "port": 5900, "password": "…"},
  "address": "10.0.0.8:5900",
  "view": "web",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 6, "result": {"web": {"port": 53127, "path": "/9c1f0be27a5d4e33/"}}}
```

- 打开前先连一次，连不上就报错，用户不用对着空的网页等。
- 登录、断开重连在网页里做，要填的在网页里问。语言照 `by.lang`，深色浅色照 `prefers-color-scheme`。
- 键盘、剪贴板的事都归网页。经浏览器看的在沙盒里，不能直接写剪贴板，要给用户一个能自己复制的地方。
- 一个 `key` 一个网页，关了收到 `connect.close`。

断了、又连上了告诉 kuaid，标签上看得见：

### `connect.state`

插件发的通知。

```json
{"jsonrpc": "2.0", "method": "connect.state", "params": {"key": "c-7f3d", "state": "down", "text": "连接被拒绝"}}
{"jsonrpc": "2.0", "method": "connect.state", "params": {"key": "c-7f3d", "state": "up"}}
```

`state` 是 `up` 或 `down`，刚打开时算 `up`；`text` 是断开的原因，可以不写。只用于网页视图。报了 `down`，网页照样留着：写原因、重新连接都归网页。

### 插件重起以后

网页开着时插件更新、崩溃：kuaid 马上把它起起来，照原来的 `key` 重发 `connect.open`，带 `"again": true`，填的和上次一样，问不到用户。回新的端口和路径，看的那一端自己换过去。接不上的报 `-32007`，标成已断开。

```json
{"jsonrpc": "2.0", "id": 2, "method": "connect.open", "params": {
  "key": "c-7f3d",
  "connect": "vnc",
  "values": {"host": "10.0.0.8", "port": 5900, "password": "…"},
  "address": "10.0.0.8:5900",
  "view": "web",
  "again": true,
  "by": {"lang": "zh-CN", "client": "desktop"}
}}
{"jsonrpc": "2.0", "id": 2, "error": {"code": -32007, "message": "已断开"}}
```

最小的一个，把一个地址的响应当画面：

```toml
[[connect]]
id = "site"
name = "网页"
views = ["web"]

[[connect.field]]
id = "url"
label = "网址"
required = true
example = "http://10.0.0.8/"
```

```js main.js
const { fetch, serve, webPage } = require("./kuai.js");

const pages = new Map();
serve({
  "connect.test": async ({ values }, { signal }) => ({ message: `HTTP ${(await fetch(values.url, { signal })).status}` }),
  "connect.open": async ({ key, values }) => {
    const page = await webPage(async (req, res) => {
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      res.end(await (await fetch(values.url)).text());
    });
    pages.set(key, page);
    return { web: page.web };
  },
}, { on: { "connect.close": ({ key }) => pages.get(key)?.close() } });
```

## 经跳板机

清单写了 `tunnel` 的，主机上能选一台 SSH 主机当跳板机，分组默认的跳板机也用。插件不用管 SSH：Kuai 用 `ssh -L` 在本机开一个端口转到主机，`tunnel` 那两个字段换成 `127.0.0.1` 和这个端口，照样连就行。

```json
{"jsonrpc": "2.0", "id": 7, "method": "connect.open", "params": {
  "key": "c-7f3e",
  "connect": "telnet",
  "values": {"host": "127.0.0.1", "port": 47213, "password": "…"},
  "address": "10.0.0.5:23",
  "view": "terminal",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 7, "result": {"terminal": {
  "argv": ["node", "/home/me/.kuai/plugins/telnet/client.js"],
  "env": {"TELNET_CONFIG": "{\"host\":\"127.0.0.1\",\"port\":47213}"},
  "cwd": ""
}}}
```

- 终端的：回命令时转发还没开，登录上跳板机才运行它。`connect.open` 里不要去连，连的事都放在那个程序里。
- 文件、网页、`connect.test` 的：发过来时已经开好。断了在原来的端口上重连，插件照常自己重试。
- 主机连不上时，本机的端口是先连上、马上断开，不是「连接被拒绝」。等对方说了话再算连上；真正的原因由 Kuai 从 SSH 那边取来写给用户。
- 只转一个 TCP 端口。要用好几个端口的（FTP）、UDP 的不要写。

## 时限和出错

`connect.test`、`connect.open` 各 60 秒，不包括等用户回答。用户取消了会收到 `cancel`。

终端的 `connect.open` 只管把命令算出来，慢的（真的去连）放在那个程序里做。明显不行的在这里就报错，原样给用户看：

```json
{"jsonrpc": "2.0", "id": 4, "method": "connect.open", "params": {"key": "c-7f3b", "connect": "docker", "values": {"container": "web"}, "address": "web", "view": "terminal", "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 4, "error": {"code": -32000, "message": "容器 web 未运行", "data": {"en": "Container web is not running"}}}
```

## 限制

- SSH 才有的不能用：密钥、转发 agent、安装公钥、端口转发、主机信息。没写 `tunnel` 的不能经跳板机。
- 没有 `files` 视图的不能传文件，没有 `terminal` 视图的不能打开终端，提示「「Telnet」没有此视图：文件」。
- 网页视图不像终端那样留着：看的那一端关了、断了就关，再开是新的一条。
- 导出成 OpenSSH、CSV 时跳过，导出成 Kuai 文件时带上，选了包含密码的连密码一起。

## 调试

```sh
kuai plugin call . connect.test '{"connect": "telnet", "values": {"host": "10.0.0.5"}, "address": "10.0.0.5"}'
kuai plugin dev .
kuai plugin connects                                              # 有哪些、要填什么
kuai ssh host add 交换机 --connect telnet/telnet --with host=10.0.0.5 --with port=2323
kuai ssh secret set 交换机                                         # 存密码；有几项密码时加 --field 说是哪一项
kuai ssh host test 交换机
kuai ssh host set 交换机 --jump 跳板机                              # 经一台 SSH 主机连
kuai ssh connect 交换机 --attach                                   # 在现在这个终端里连，Ctrl+] 离开
kuai ssh file list 资料                                            # 文件视图；还有 get、put、mkdir、rename、chmod、delete
kuai ssh connect 前台 --view web                                   # 网页视图：写出地址，在浏览器里开，Ctrl+C 关闭
kuai plugin log telnet -f
```
