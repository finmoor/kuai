# 带上 MCP 服务和项目

用户在 Kuai 里加一次 MCP 服务，由 Kuai 启动的各家 AI 程序都能用。每家认的写法不一样，由做这家程序的插件说怎么带：改命令、写文件，或者告诉它的后台服务。用户自己的配置文件不动，它自己配的服务照常生效。

用户的项目可以有好几个目录：会话开在起始目录，别的目录程序也要能读写，还要知道有哪些、动手前先读哪些规则。这也在起程序时带上，见 [项目](#项目)。

开会话的每个入口都会问：新建、转交、归档继续、休眠继续、定时任务、运行环境里的。没做的，会话照样开，右侧栏写明没带上。

外挂插件：[`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)（传一个文件）、[`qwen-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/qwen-agent)（只有定义）。

## 清单

写一种参数就够的，不用代码：

```toml
[agent]
for = "codebuddy"

[agent.carry]
sse = true                                                 # 认旧的 SSE 传输，不写是不认
mcp = { flag = "--mcp-config", format = "mcpServers" }     # 写成一个文件，路径传给这个参数
```

只有定义、没有代码的程序写在 `[program.carry]`，写法一样：

```toml
[program]
id = "example"
name = "Example"
bins = ["example"]

[program.carry]
mcp = { file = "~/.example/settings.json", at = "mcpServers", format = "httpUrl" }
```

| 键 | 说明 |
|---|---|
| `flag` | 参数名。Kuai 写成 `参数=文件`，命令里已经有这个参数的不加 |
| `file` | 只认自己配置文件的才用：是哪个 JSON 文件。写进去以前 Kuai 先问用户，只动自己加的条目，停用后移除 |
| `at` | 服务放在文件里的哪一项，不写是 `mcpServers` |
| `format` | 一个服务怎么写，见下 |

| `format` | 命令 | 网址 |
|---|---|---|
| `mcpServers` | `{"command": "npx", "args": ["-y", "a"], "env": {}}` | `{"type": "http", "url": "https://…", "headers": {}}` |
| `httpUrl` | 同上 | `{"httpUrl": "https://…", "headers": {}}` |
| `serverUrl` | 同上 | `{"serverUrl": "https://…", "headers": {}}` |

一个参数不够的，在 [`session`](session.md) 组里列功能点，自己写代码：

```toml
[agent]
for = "pi"

[[agent.group]]
id = "session"
features = [
  { id = "carry" },            # carry.apply
  { id = "carry.sync" },       # 只给按目录登记的程序
  { id = "carry.own" },        # 它自己配了哪些
]
```

列了 `carry` 的不看 `mcp`。

### 项目

会话开在一个项目的起始目录里时，Kuai 有两样要给程序：别的目录、一份说明（几行英文，有哪些目录、各有哪些规则文件）。

```toml
[agent]
for = "example"

[agent.carry]
dirs = "--add-dir"                            # 让它能读写会话目录以外的一个目录，几个目录写几次
note = { flag = "--append-system-prompt" }    # 说明写成一个文件，路径传给这个参数
```

| 键 | 说明 |
|---|---|
| `dirs` | 参数名，Kuai 写成 `参数=目录`。程序不管会话目录以外的，不写 |
| `note.flag` | 把一个文件里的话加进系统提示词的参数 |
| `note.rules` | 它会读 `dirs` 带上的目录里的规则文件：叫什么，如 `note = { rules = "AGENTS.md" }`。Kuai 多带一个只放说明的目录 |
| `note.apply` | 写 `true`：由 `carry.apply` 带上，见下 |

`note` 里写一个。不写的，带得上 MCP 服务的程序有一个工具 `project_background`，它干活以前自己去读，不如直接给的可靠。

技能不用带：Kuai 在各家的技能目录里放链接，内容只有一份。旧版本不认链接的程序，写从哪一版起认，更旧的放副本：

```toml
[agent]
for = "example"

[agent.carry]
skill_links = "1.6.2"
```

## 代码

一家用 `--servers <文件>` 带服务、网址和命令写法和别家不一样的程序：

```toml
[program]
id = "example"
name = "Example"
bins = ["example"]

[agent]
for = "example"

[[agent.group]]
id = "session"
features = [{ id = "carry" }]
```

```js main.js
const path = require("node:path");
const { serve } = require("./kuai.js");

serve({
  "carry.apply": ({ dir, mcp }) => {
    const one = ({ type, command, args, env, url, headers }) =>
      type === "stdio" ? { run: [command, ...(args ?? [])], env } : { address: url, headers };
    const servers = Object.fromEntries(mcp.filter(({ type }) => type !== "sse").map((server) => [server.name, one(server)]));
    const file = path.join(dir, "servers.json");
    return { insert: [`--servers=${file}`], files: [{ path: file, text: JSON.stringify(servers) }] };
  },
});
```

## 消息

### `carry.apply`

起程序以前问一次，回怎么改命令、写哪些文件。

```json
{"jsonrpc": "2.0", "id": 30, "method": "carry.apply", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "codex", "argv": ["codex", "resume", "0199a1", "-p", "work"], "env": {"CODEX_HOME": "/home/me/.codex-work"}, "user": {"root": false}},
  "how": "resume",
  "conversation": "0199a1",
  "dir": "/home/me/.kuai/launch/t12",
  "mcp": [
    {"name": "linear", "type": "stdio", "command": "/home/me/.kuai/bin/kuai", "args": ["mcp", "run", "linear", "--ticket", "/home/me/.kuai/launch/t12/ticket"]},
    {"name": "context7", "type": "http", "url": "https://mcp.context7.com/mcp"}
  ]
}}
{"jsonrpc": "2.0", "id": 30, "result": {
  "insert": ["-c", "mcp_servers.linear={command='/home/me/.kuai/bin/kuai',args=['mcp','run','linear','--ticket','/home/me/.kuai/launch/t12/ticket']}"],
  "refused": [{"option": "context7", "why": "使用自身配置中的同名服务", "why_en": "Using the server of the same name in its own configuration"}]
}}
```

- `ctx.argv` 是要运行的命令，`ctx.env` 是这次真正生效的变量。`how`：`start` 新开，`resume` 接着以前的，`run` 答完就退出。在运行环境里的另有 `runner`。
- `mcp` 每条是一个服务：`type` 是 `stdio`（`command`、`args`、`env`）、`http`（`url`、`headers`）、`sse`（清单里写了 `sse = true` 才给）。
- 这里没有密钥：有密钥的服务已经写成 `kuai mcp run …`，原样写进去就行，不要改里面的参数。
- `insert` 接在程序名后面，`drop` 是 `argv` 里要去掉的第几个（从 0 数）。命令别的地方原样。命令会敲进用户的 shell，一行放不下太多：长的内容写成文件，只传路径。
- `files` 只能写在 `dir` 里，或者程序的配置目录里、名字以 `kuai-` 开头。由 kuaid 写，会话结束后删。
- `env` 是起程序时另外设的变量。
- 不要让程序改用另一份配置：它会把用户在会话里换的模型、信任的文件夹存进那一份，会话一关就没了。
- 用户自己的配置不要丢：命令里已经用了同一个参数的，把那一份的内容合进来。
- 带不了的放进 `refused`：`[{"option": "linear", "why": "…", "why_en": "…"}]`，右侧栏写给用户看。
- 会话开在项目里、清单写了 `note = { apply = true }` 的，另有 `project`：`{"name": "Mochi", "dirs": ["/src/server"], "note": "<project …>…", "file": "/home/me/.kuai/launch/t12/project.md"}`。`note` 有好几行，敲不进命令，同一份写在 `file` 里；`dirs` 由 Kuai 照清单加，不用管。带不了的回 `"project": {"option": "project", "why": "…", "why_en": "…"}`。

### `carry.sync`

程序的后台服务几个会话共用、MCP 按目录登记的：`carry.apply` 回 `"shared": true`，kuaid 接着用这个方法告诉它各个目录现在该有哪些。整份给，说几次结果都一样；会话开始、结束，kuaid 重启都会说。

```json
{"jsonrpc": "2.0", "id": 31, "method": "carry.sync", "params": {
  "ctx": {"os": "linux", "home": "/home/me", "cwd": "", "program": "opencode", "argv": [], "user": {"root": false}},
  "places": [
    {"cwd": "/home/me/app", "mcp": [{"name": "context7", "type": "http", "url": "https://mcp.context7.com/mcp"}]}
  ],
  "ours": ["context7", "linear"]
}}
{"jsonrpc": "2.0", "id": 31, "result": {"refused": []}}
```

- `ours` 是 Kuai 登记过的全部名字：各个目录里叫这些名字、`places` 里又没有的去掉，别的不动。刚没有会话用着的目录也写在 `places` 里，`mcp` 空着：插件重新启动过，不记得在那里登记过什么，照样去得掉。
- 服务没在运行就回 `{"away": true}`，不要为了这个把它起起来：kuaid 过一会儿再说。
- 已经登记过、没有变的不要重来：同一个目录里别的会话正用着。

### `carry.lost`

插件发的通知：它连着的服务重启过，登记的没了。kuaid 再发一次 `carry.sync`。

```json
{"jsonrpc": "2.0", "method": "carry.lost", "params": {"program": "opencode"}}
```

### `carry.own`

它自己的配置里有哪些 MCP 服务。同名的用它自己的，Kuai 的不带；用户也从这里导入。参数是 `ctx`，`cwd` 空着的只要用户级的。

```json
{"jsonrpc": "2.0", "id": 32, "method": "carry.own", "params": {"os": "linux", "home": "/home/me", "cwd": "/home/me/app", "program": "pi", "argv": [], "user": {"root": false}}}
{"jsonrpc": "2.0", "id": 32, "result": {"mcp": [
  {"name": "docs", "type": "http", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer …"}, "path": "/home/me/.pi/agent/mcp.json"},
  {"name": "team", "type": "stdio", "command": "npx", "args": ["-y", "team-mcp"], "path": "/home/me/app/.pi/mcp.json", "shared": true, "off": true}
]}}
```

- 同名的只回真正生效的那一个。`path` 是哪个文件；`off` 是停用着；`shared` 是写在仓库里的，不让导入。
- 只读文件，不要运行程序去问：它会把每个服务都启动一遍。

## 时限和出错

- `carry.*` 最多等 10 秒，走 `act` 那条道。没回、出错，会话照原来的命令启动，右侧栏写明没带上。
- `kuai mcp run` 是 Kuai 自己的一个 MCP 服务：替程序启动命令、连接网址，密钥由 Kuai 加上，不出现在配置和命令行里。

## 调试

```sh
kuai plugin call . carry.apply '{"ctx": {"os": "linux", "home": "/home/me", "cwd": "/tmp", "program": "pi", "argv": ["pi"]}, "dir": "/tmp/x", "mcp": [{"name": "a", "type": "http", "url": "https://example.com/mcp"}]}'
kuai mcp list                   # 清单，各家程序自己配的
kuai mcp add https://mcp.deepwiki.com/mcp
kuai session new -- pi          # 开一个，在里面看 MCP 服务连上没有
```
