# 文件系统

把一种文件当目录打开：压缩包、磁盘映像。插件说里面有什么、取出其中一个文件，列目录、读、预览由 kuaid 接上，和普通目录一样用。只读。

[连接方式](connect.md#文件视图)的文件视图也用这里的 `files.*`，那边能写。

用在文件页（在文件树里展开）和命令行 `kuai fs list`、`stat`、`read`、`preview`，路径写成 `dist.zip/里面的路径`；AI 程序也用这几条。

外挂插件：[`archive`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/archive)，zip、tar、tar.gz、tgz。

## 清单

```toml
[[files]]
id = "archive"                              # 小写字母、数字、-、_
name = "压缩包"
name_en = "Archives"                        # 界面是英文时用；不写用 name
extensions = ["zip", "tar", "tar.gz", "tgz"]  # 不带点，不分大小写
os = ["linux", "macos", "windows"]          # 哪几种系统的主机上有；不写是都有
```

几种都对得上的照最长的后缀认（`a.tar.gz` 先看 `tar.gz`）；一样长的，用户指定的先（`kuai plugin use .zip <插件>`），再是另装的（后装的在前），最后是随 Kuai 提供的。只看文件名，内容对不对由插件认。

## 代码

只认 tar、tar.gz 里的普通文件和目录，整个读进内存。大的、长名字、链接怎么做见 `archive`：

```js main.js
const fs = require("node:fs/promises");
const zlib = require("node:zlib");
const { codes, fail, serve } = require("./kuai.js");

/** 开着的：key → 路径 → 一项。文件的内容在 body 里 */
const opened = new Map();

/** tar 是一个个 512 字节的头，后面跟着内容，补齐到 512 的倍数。 */
function read(bytes) {
  const found = new Map([["/", { name: "", dir: true }]]);
  for (let at = 0; bytes[at]; ) {
    const field = (from, size) => bytes.toString("utf8", at + from, at + from + size).split("\0")[0].trim();
    if (field(257, 5) !== "ustar") throw fail("不是 tar", { code: codes.BROKEN, en: "Not a tar file" });
    const number = (from, size) => parseInt(field(from, size), 8) || 0;
    const path = `/${field(0, 100).replace(/^\.?\/|\/$/g, "")}`;
    const [size, body] = [number(124, 12), at + 512];
    const kind = field(156, 1);
    if (path !== "/" && /^[05]?$/.test(kind)) {
      const name = path.slice(path.lastIndexOf("/") + 1);
      found.set(path, { name, dir: kind === "5", size, mtime: number(136, 12) * 1000, mode: number(100, 8), body: bytes.subarray(body, body + size) });
    }
    at = body + Math.ceil(size / 512) * 512;
  }
  return found;
}

function find(key, path) {
  const found = opened.get(key)?.get(path);
  if (!found) throw fail("不存在", { code: codes.MISSING, en: "Not found" });
  return found;
}

const entry = ({ body, ...rest }) => rest;

serve({
  async "files.open"({ key, source }) {
    const bytes = await fs.readFile(source);
    const packed = bytes[0] === 0x1f && bytes[1] === 0x8b;
    opened.set(key, read(packed ? zlib.gunzipSync(bytes) : bytes));
    return { root: "/", can: [] };
  },
  "files.list"({ key, path }) {
    find(key, path);
    const under = path === "/" ? "/" : `${path}/`;
    const inside = [...opened.get(key)].filter(([one]) => one.startsWith(under) && one !== "/" && !one.slice(under.length).includes("/"));
    return { entries: inside.map(([, one]) => entry(one)) };
  },
  "files.stat": ({ key, path }) => entry(find(key, path)),
  "files.get": ({ key, path, to, limit }) => fs.writeFile(to, find(key, path).body.subarray(0, limit)),
}, {
  on: { "files.close": ({ key }) => opened.delete(key) },
});
```

## 消息

路径都是文件里面的，`/` 开头、`/` 隔开。kuaid 查过：没有 `..`、控制字符。

### `files.open`

打开一个。第一次有人看它时发，几个客户端看的是同一份。

```json
{"jsonrpc": "2.0", "id": 2, "method": "files.open", "params": {
  "key": "a1",
  "files": "archive",
  "source": "/home/me/app/dist.tar.gz",
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"root": "/", "can": []}}
```

- `key` 是 kuaid 起的，后面几条照它说是哪一个。`files` 是清单里的编号，`source` 是文件在主机上的完整路径。
- `root`：从哪个目录看起，不写是 `/`。`can`：能改什么（`write`、`mkdir`、`rename`、`remove`、`chmod`）。用 `[[files]]` 打开的都当只读，写空的。
- 要从头读一遍才知道有什么的，在这里读完记下，后面的才快。
- 插件重起过，下次有人看时再发一次，`key` 不变，带 `"again": true`。文件改过（大小、修改时间变了）的换一个 `key` 重新打开。
- 不要一直开着 `source`：Windows 上开着的文件删不掉。

```json
{"jsonrpc": "2.0", "id": 9, "method": "files.open", "params": {
  "key": "a1",
  "files": "archive",
  "source": "/home/me/app/dist.tar.gz",
  "by": {"lang": "zh-CN"},
  "again": true
}}
{"jsonrpc": "2.0", "id": 9, "result": {}}
```

### `files.list`

列一层。

```json
{"jsonrpc": "2.0", "id": 3, "method": "files.list", "params": {"key": "a1", "path": "/app"}}
{"jsonrpc": "2.0", "id": 3, "result": {"entries": [
  {"name": "bin", "dir": true, "mtime": 1797871210000, "mode": 493},
  {"name": "README.md", "size": 1204, "mtime": 1797871210000, "mode": 420},
  {"name": "current", "dir": true, "link": true, "mtime": 1797871210000, "mode": 493}
]}}
```

- `mtime` 是毫秒，`mode` 是权限位（493 就是八进制的 755）；不知道的不写。
- 符号链接写 `"link": true`，别的几样照它指向的写。指到这个文件外面的不要跟过去，当成空文件。
- 名字里带 `/`、控制字符的，叫 `.`、`..` 的，kuaid 不要。
- `.git` 照列，kuaid 自己挑。

### `files.stat`

问一项，回答和 `files.list` 里的一项一样。没有回 `-32012`。

```json
{"jsonrpc": "2.0", "id": 4, "method": "files.stat", "params": {"key": "a1", "path": "/app/README.md"}}
{"jsonrpc": "2.0", "id": 4, "result": {"name": "README.md", "size": 1204, "mtime": 1797871210000, "mode": 420}}
```

### `files.get`

取出一个文件，边取边写进 `to`。

```json
{"jsonrpc": "2.0", "id": 5, "method": "files.get", "params": {
  "key": "a1",
  "path": "/app/README.md",
  "to": "/home/me/.kuai/run/archives/4120-7.md",
  "limit": 1204,
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 5, "result": {}}
```

- `to` 是 kuaid 建好的空文件，由它删。只往里写，不要删了重建。
- `limit` 是最多写几个字节：压缩包里的照 `files.stat` 报的大小，别的主机上的照盘上还放得下多少。到了就停，不算出错。
- 边取边写：kuaid 看它多大算进度，取到的先给用户看。30 秒没变大就不等了；开始写以前要先做很久的（压过的包要从头解到那里），用 [`host.progress`](protocol.md#hostprogress) 报做到哪了。

### `files.put`

把主机上的 `from` 写到 `path`。这一条和下面几条只有连接方式的文件视图用，`can` 里写了的才来。

```json
{"jsonrpc": "2.0", "id": 10, "method": "files.put", "params": {
  "key": "c-7f3c",
  "path": "/www/index.html",
  "from": "/home/me/site/index.html",
  "replace": true,
  "mtime": 1797871210000,
  "mode": 420,
  "by": {"lang": "zh-CN", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 10, "result": {}}
```

- `replace` 不写、`path` 又有了的回 `-32014`。
- 没写完、出错、取消了的，原来的文件不能动：先写成别的名字，写完换上去。
- `mtime`、`mode` 是写好后设成的修改时间、权限；0 是不设。设不了不算出错。
- 用 [`host.progress`](protocol.md#hostprogress) 的 `done` 报写了几个字节，进度照它显示。`total` 不用写。

### `files.mkdir`

新建一层目录。已经有了的回 `-32014`。

```json
{"jsonrpc": "2.0", "id": 11, "method": "files.mkdir", "params": {"key": "c-7f3c", "path": "/www/img"}}
{"jsonrpc": "2.0", "id": 11, "result": {}}
```

### `files.rename`

改名、移动。`replace` 同 `files.put`。

```json
{"jsonrpc": "2.0", "id": 12, "method": "files.rename", "params": {"key": "c-7f3c", "path": "/www/a.txt", "to": "/www/old/a.txt", "replace": true}}
{"jsonrpc": "2.0", "id": 12, "result": {}}
```

### `files.chmod`

```json
{"jsonrpc": "2.0", "id": 13, "method": "files.chmod", "params": {"key": "c-7f3c", "path": "/www/run.sh", "mode": 493}}
{"jsonrpc": "2.0", "id": 13, "result": {}}
```

### `files.remove`

删文件，或目录连里面的一起。符号链接只删链接。要删很久的用 `host.progress` 报 `done`，不然算没有响应。

```json
{"jsonrpc": "2.0", "id": 14, "method": "files.remove", "params": {"key": "c-7f3c", "path": "/www/old", "by": {"lang": "zh-CN", "ask": "f0c1a9…"}}}
{"jsonrpc": "2.0", "id": 14, "result": {}}
```

### `files.close`

通知，不看了：3 分钟没人看，或文件变了。记着的可以丢掉。

```json
{"jsonrpc": "2.0", "method": "files.close", "params": {"key": "a1"}}
```

有开着的时候，插件不会因为闲着被结束。

## 时限和出错

| | |
|---|---|
| `files.open` | 60 秒 |
| `files.list`、`files.stat` | 10 秒 |
| `files.mkdir`、`files.rename`、`files.chmod` | 60 秒 |
| `files.get` | `to` 30 秒没变大 |
| `files.put`、`files.remove` | 30 秒没报过进度 |

不等了的发 `cancel`，见[取消](protocol.md#取消)。

| 错误码 | 什么时候用 | 用户看到 |
|---|---|---|
| `-32012` | 没有这一项 | 未找到 `路径` |
| `-32009` | 文件坏了，或不是这种格式 | 文件已损坏或格式不符 |
| `-32011` | 加了密 | 文件已加密，无法打开 |
| 别的 | | 无法读取 `路径`：`message` |

前三种的 `message` 不显示，写进 kuaid 的日志。

连接方式的文件视图：

| 错误码 | 什么时候用 | 用户看到 |
|---|---|---|
| `-32012` | 没有这一项 | 文件或目录不存在 |
| `-32013` | 不让看、不让改 | 权限不足 |
| `-32014` | 已经有了 | 目标已存在 |
| `-32001` | 对方不支持 | 主机不支持此操作 |
| 别的 | | `message` |

```json
{"jsonrpc": "2.0", "id": 6, "method": "files.stat", "params": {"key": "a1", "path": "/app/none"}}
{"jsonrpc": "2.0", "id": 6, "error": {"code": -32012, "message": "不存在", "data": {"en": "Not found"}}}
```

## 调试

```sh
kuai plugin call . files.open '{"key": "a", "files": "archive", "source": "/home/me/app/dist.tar.gz"}' files.list '{"key": "a", "path": "/"}'
kuai plugin dev .
kuai fs list dist.tar.gz                  # 最外面一层
kuai fs list dist.tar.gz/app --json
kuai fs stat dist.tar.gz/app/README.md
kuai fs read dist.tar.gz/app/README.md
kuai plugin log archive -f
```

拿几份难的试：别的系统上压的、中文名字、带链接的、加了密的、截断的、几个 GB 的。
