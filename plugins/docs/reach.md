# 接入方式

不经 SSH 连接一台主机：容器、WSL 发行版、`kubectl exec` 进得去的地方。插件只回答「用什么命令进去」，在里面安装 Kuai、启动、握手、转发端口都由 Kuai 做，和 SSH 主机一样用。

命令行：`kuai plugin reaches` 列出有哪些，`kuai host add`、`kuai host set` 用 `--reach` 指定。自动列出能进的地方用[主机来源](hosts.md)，那边的一条带上 `reach` 就行。

外挂插件：[`docker-reach`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-reach)，进 Docker、Podman 容器；[`wsl-reach`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/wsl-reach)，进 WSL 发行版。

## 清单

```toml
[[reach]]
id = "docker"              # 小写字母、数字、-、_
name = "Docker 容器"
name_en = "Docker container"
os = ["windows", "linux"]  # 哪几种系统的主机上有，不写是都有

[[reach.field]]            # 要用户填的，写法见 settings.md
id = "container"
label = "容器"
label_en = "Container"
example = "web"
required = true
source = true              # 有哪些可选由插件给，见 settings.md 的 field.options
```

填的跟着主机名单走，各端都看得到，所以不能有密码（`kind = "secret"`）。要登录的，进去时用 [`host.ask`](protocol.md#hostask) 问，换来的令牌放 [`host.keep`](protocol.md#hostkeepgethostkeepsethostkeepdelete)。

## 代码

```js main.js
const { fail, run, serve } = require("./kuai.js");

/** 运行一条 docker 命令，回它写的；不成的把它写的错报出去。 */
async function docker(args, signal) {
  const { code, stdout, stderr } = await run("docker", args, { signal });
  if (code) throw fail(stderr.trim());
  return stdout.trim();
}

serve({
  async "reach.command"({ values: { container }, wake }, { signal }) {
    const running = await docker(["container", "inspect", "-f", "{{.State.Running}}", container], signal);
    if (running !== "true") {
      if (!wake) throw fail(`容器 ${container} 未运行`, { en: `Container ${container} is not running` });
      await docker(["start", container], signal);
    }
    return { prefix: ["docker", "exec", "-i", container], os: "linux" };
  },

  // container 这一格有哪些可选
  async "field.options"({ query }, { signal }) {
    const names = (await docker(["ps", "-a", "--format", "{{.Names}}"], signal)).split("\n");
    return { options: names.filter((name) => name.includes(query)).map((value) => ({ value })) };
  },
});
```

## 消息

### `reach.command`

用什么命令进去。每次连接、测试连接时问一次。

```json
{"jsonrpc": "2.0", "id": 2, "method": "reach.command", "params": {
  "reach": "docker",
  "values": {"container": "web"},
  "wake": true,
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "prefix": ["docker", "exec", "-i", "web"],
  "shell": ["sh", "-c"],
  "env": {},
  "os": "linux",
  "keep": false
}}
```

- `reach` 是清单里的编号；`values` 是添加主机时填的，没填的给默认值。
- `wake`：没开着的可不可以开起来。后台重连、只看一眼时是 `false`，这时没人在场，`by` 里没有 `ask`：没开着、要登录的直接报错。
- `prefix`：程序和参数。Kuai 在主机上运行 `prefix`＋`shell`＋一整行脚本，标准输入输出当管子用，一次连接要运行几次。程序照 PATH 找，也可以给完整路径。
- `shell`：里面用什么运行脚本，脚本是它的最后一个参数。不写时 Linux 用 `["sh", "-c"]`，Windows 用 `["powershell", "-NoProfile", "-Command"]`。
- `env`：运行 `prefix` 时另加的环境变量。
- `os`：里面是 `linux` 还是 `windows`。知道就写，不写会两种都试。
- `keep`：里面有会话时，没有窗口连着也不断开。断开了会自己关掉的才写（WSL），别的里面 Kuai 自己常驻。

`prefix` 要做到：

- 标准输入输出原样通过：不分配终端（`docker exec` 用 `-i`，不要 `-t`），不改换行，不往标准输出写自己的话。
- 后面的参数原样交给里面的程序，不再经一层 shell。
- 标准输入关了、程序被结束了就退出。

## 时限和出错

60 秒，包括把它启动起来的时间，不包括等用户回答。用户取消了会收到 `cancel`。

报的错原样给用户看，不再试别的写法。停着、找不到、没有权限各说各的：

```json
{"jsonrpc": "2.0", "id": 3, "method": "reach.command", "params": {"reach": "docker", "values": {"container": "web"}, "wake": false, "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32000, "message": "容器 web 未运行", "data": {"en": "Container web is not running"}}}
```

命令运行起来以后失败的（`docker` 没连上、容器中途停了），用户看到的是它往标准错误写的最后几行。

## 限制

- 里面要能运行 Kuai：Linux 要 x86_64 或 arm64，有 `sh`、`uname`、`gzip`；要用 Git 页的话里面要装 `git`。
- Windows 主机上从网页、手机、命令行第一次连接 Linux 容器会提示没有安装包：先用电脑版连一次，由它带过去。
- 重建容器以后要重新安装 Kuai，里面的会话、设置也没了。要留着就把用户主目录下的 `.kuai` 挂成卷。
- 和主机共用主目录的容器（distrobox、toolbox、`-v ~:/root`）另用一套会话和设置，放在 `~/.kuai/in/<容器>`。先在容器里用、后在主机上用的，要先在容器里运行 `kuai daemon stop`，主机才用得上自己的。
- `keep` 靠这台主机的常驻进程连着：它升级、重启时没有窗口连着的话，WSL 里的会话会结束。
- 不经 SSH 的主机不能当跳板机，密钥和密码也不同步过去。

## 调试

```sh
kuai plugin call . reach.command '{"reach": "docker", "values": {"container": "web"}, "wake": false}'
kuai plugin dev .
kuai plugin reaches                                               # 有哪些、要填什么
kuai plugin options docker-reach reach/docker container           # container 这一格有哪些可选
kuai host add web --reach docker-reach/docker --with container=web
kuai host test web                                                # 进得去吗，里面是什么系统
kuai --host web session new
kuai plugin log docker-reach -f
```
