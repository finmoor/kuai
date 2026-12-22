# 连接方式

SSH 页里不用 SSH 的主机：Telnet、FTP、容器里的 shell、各家自己的远程登录工具。插件只管连上，终端、文件、列表、分组、备注、各台主机之间的同步都是 Kuai 的，和 SSH 主机放在一起。

命令行：`kuai plugin connects` 列出有哪些，`kuai ssh host add`、`kuai ssh host set` 用 `--connect` 指定，`kuai ssh connect` 连接终端，`kuai ssh file` 传文件。自动列出一批用[主机来源](hosts.md)，那边的一条带上 `connect` 就行。

外挂插件：[`telnet`](../extra/telnet)，连接 Telnet 设备；[`docker-shell`](../extra/docker-shell)，打开容器的 shell，不在里面安装 Kuai；[`ftp`](../extra/ftp)，FTP 服务器上的文件。要在里面安装 Kuai、用全部功能的是[接入方式](reach.md)。

## 清单

```toml
[[connect]]
id = "telnet"              # 小写字母、数字、-、_
name = "Telnet"
name_en = "Telnet"         # 界面是英文时用，不写用 name
icon = "icon.svg"
os = ["windows", "linux"]  # 哪几种系统的主机上有，不写是都有
views = ["terminal"]       # 能怎么看：terminal 终端、files 文件。可以写几种
names = {terminal = "控制台"}        # 视图的名字，不写是「终端」「文件」
names_en = {terminal = "Console"}
address = "{host}:{port}"  # 列表里写的地址：{字段的编号}

[[connect.field]]          # 每台主机要填的，写法见 settings.md
id = "host"
label = "地址"
label_en = "Address"
example = "10.0.0.5"
required = true

[[connect.field]]
id = "port"
label = "端口"
label_en = "Port"
kind = "number"

[[connect.field]]
id = "password"
label = "密码"
label_en = "Password"
kind = "secret"
```

- `address` 没填的那一格连同它前面的标点一起去掉：上面没填端口时是 `10.0.0.5`。不写 `address` 的把填了的连着写。有默认值的照填的写，不代默认值。不能写密码。
- 填的跟着主机名单走，各端都看得到，也同步到别的主机。密码类的（`kind = "secret"`）另存，和 SSH 密码一起同步；改了地址就不再用，要重新填。
- 密码类的不要写 `required`：用户不想存的，连接时用 [`host.ask`](protocol.md#hostask) 问他。
- 没装这个插件的主机上照样列着、能改分组和备注，连接时提示「需要插件「telnet」」。所以 `id` 和字段的编号定了就不要改。

## 消息

### `connect.test`

连得上吗。`kuai ssh host test` 和表单的「测试连接」用。

```json
{"jsonrpc": "2.0", "id": 2, "method": "connect.test", "params": {
  "connect": "telnet",
  "values": {"host": "10.0.0.5", "port": 23, "password": "…"},
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"message": "SW-3F-01"}}
```

- `connect` 是清单里的编号；`values` 是这台主机填的，密码也在，没填的给默认值。
- `message` 写连到的是什么（版本、欢迎词的第一行），可以没有。连不上就报错。
- 只看一眼：不要改对方的东西，连上就断开。

### `connect.open`

打开。每开一个终端发一次；文件见[文件视图](#文件视图)。

```json
{"jsonrpc": "2.0", "id": 3, "method": "connect.open", "params": {
  "key": "c-7f3a",
  "connect": "telnet",
  "values": {"host": "10.0.0.5", "port": 23, "password": "…"},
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
- 要的是哪种视图就回哪一样：`terminal` 或 `files`。
- `terminal`：kuaid 在伪终端里运行 `argv`，它的输入输出就是用户看到的终端。程序照插件的 PATH 找，也可以给完整路径；用 Node.js 写的给 `process.execPath`。`env` 是另加的环境变量，`cwd` 不写是用户主目录。
- 密码放 `env`，不要放 `argv`：同一台主机上谁都看得到别人的命令行。

`argv` 那个程序要做到：

- 连上以后再往标准输出写。第一段输出到了就算连上，在那之前用户看到的是「正在连接」。对方不先说话的，自己写一句「已连接 …」。
- 连不上、断了：原因写标准错误，退出码不是 0。标准错误不进终端，最后三行给用户看。
- 正常结束的退出码是 0。
- 窗口大小变了照终端的规矩知道：Linux 是 `SIGWINCH`，Node.js 是 `process.stdout` 的 `resize`。

### `connect.close`

通知。终端关了、程序退出了；文件 3 分钟没人看。插件自己为这一次开的（本机的服务、临时文件）收掉。

```json
{"jsonrpc": "2.0", "method": "connect.close", "params": {"key": "c-7f3a"}}
```

插件更新、停用、自己退出时不发。开着的终端不受影响：里面的程序是单独的进程；文件下次用时重新 `connect.open`。

### 文件视图

`views` 里写了 `files` 的，SSH 页的「文件」、`kuai ssh file` 能打开。`connect.open` 的 `view` 是 `files`，连上、登录好再回：

```json
{"jsonrpc": "2.0", "id": 5, "method": "connect.open", "params": {
  "key": "c-7f3c",
  "connect": "ftp",
  "values": {"host": "ftp.example.com", "user": "ops", "password": "…", "tls": "auto"},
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

```js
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

## 时限和出错

`connect.test`、`connect.open` 各 60 秒，不包括等用户回答。用户取消了会收到 `cancel`。

终端的 `connect.open` 只管把命令算出来，慢的（真的去连）放在那个程序里做。明显不行的在这里就报错，原样给用户看：

```json
{"jsonrpc": "2.0", "id": 4, "method": "connect.open", "params": {"key": "c-7f3b", "connect": "docker", "values": {"container": "web"}, "view": "terminal", "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 4, "error": {"code": -32000, "message": "容器 web 未运行", "data": {"en": "Container web is not running"}}}
```

## 限制

- SSH 才有的不能用：密钥、转发 agent、安装公钥、端口转发、主机信息、跳板机。
- 没有 `files` 视图的不能传文件，没有 `terminal` 视图的不能打开终端，提示「「Telnet」没有此视图：文件」。
- 导出成 OpenSSH、CSV 时跳过，导出成 Kuai 文件时带上，选了包含密码的连密码一起。

## 调试

```sh
kuai plugin dev .
kuai plugin connects                                              # 有哪些、要填什么
kuai ssh host add 交换机 --connect telnet/telnet --with host=10.0.0.5 --with port=2323
kuai ssh secret set 交换机                                         # 存密码；有几项密码时加 --field 说是哪一项
kuai ssh host test 交换机
kuai ssh connect 交换机 --attach                                   # 在现在这个终端里连，Ctrl+] 离开
kuai ssh file list 资料                                            # 文件视图；还有 get、put、mkdir、rename、chmod、delete
kuai plugin log telnet -f
```
