# 主机来源

自动列出一批主机：云服务商的实例、虚拟局域网里的电脑、公司的主机清单。列出来的叠在「远程」页上，一个来源一组，和自己加的一样连接。

列出来的只读：不存盘，不同步到别的主机，插件停用就不见了。要改的由用户另存为自己的主机。命令行：`kuai plugin hosts`，`kuai ssh host list`、`kuai ssh connect` 里也有。

外挂插件：[`tailscale-hosts`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/tailscale-hosts)，列出 Tailscale 网络里的主机；[`docker-reach`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-reach)、[`docker-shell`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-shell)，列出容器。

## 清单

```toml
[[hosts]]
id = "tailscale"           # 小写字母、数字、-、_
name = "Tailscale"
every = 5                  # 几分钟列一次，不写是 10。没有客户端连着时不按时列

[[hosts.field]]            # 要用户填的，写法见 settings.md
id = "tag"
label = "仅列出此标签"
label_en = "Only this tag"
example = "tag:server"
```

- 可带 `name_en`（界面是英文时用）、`os`（哪几种系统的主机上有，如 `["linux"]`；不写是都有）。
- 默认用户名、默认密钥不用声明：列的用 SSH 连，Kuai 就给这两格。

## 代码

```js main.js
const { codes, fail, run, serve } = require("./kuai.js");

serve({
  async "hosts.list"({ values }, { signal }) {
    const { stdout, stderr } = await run("tailscale", ["status", "--json"], { signal });
    let status;
    try {
      status = JSON.parse(stdout);
    } catch {
      throw fail(stderr.trim() || "tailscale 的回答无法识别", { code: codes.UNEXPECTED });
    }
    if (status.BackendState !== "Running") throw fail("Tailscale 未登录", { code: codes.LOGIN, en: "Tailscale is not logged in" });

    const peers = Object.values(status.Peer ?? {}).filter(({ Tags }) => !values.tag || Tags?.includes(values.tag));
    return {
      hosts: peers.map((peer) => ({
        id: peer.ID,
        name: peer.HostName,
        address: peer.TailscaleIPs[0],
        note: peer.OS,
        state: peer.Online ? "on" : "off",
      })),
    };
  },
});
```

## 消息

### `hosts.list`

现在有哪些主机。到时候了、用户点了刷新、启用了插件、改了设置时发。

```json
{"jsonrpc": "2.0", "id": 2, "method": "hosts.list", "params": {
  "hosts": "tailscale",
  "values": {"tag": "tag:server"},
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"hosts": [
  {"id": "nWeb", "name": "web", "address": "100.64.0.8", "note": "linux", "state": "on"},
  {"id": "nBuild", "name": "build", "address": "100.64.0.9", "user": "ci", "port": 2222, "state": "off"}
]}}
```

- `hosts` 是清单里的编号；`values` 是这个来源填的，没填的给默认值。
- `id` 每次都要一样：开着的会话、存着的密码照它认。字母、数字和 `-`、`_`、`.`，最多 100 个字。不要用序号、地址。
- `address` 是主机名或 IP，不带用户名、端口。`user` 不知道就不写，用来源的「默认用户名」，再没有照 ssh 自己的；`port` 不写是 22。
- `name` 不写用地址；`note` 是一句备注。
- `state`：`on` 开着，`off` 没开。不写当开着。没开的照样列。
- 每次给全部：没给的就从名单上拿掉。最多 2000 台。
- 编号、地址、用户名写得不对的那一台不列。
- 不经 SSH 进去的（容器）不写 `address`，写 `reach`：用自己的哪一种[接入方式](reach.md)、替用户填好的值。它列在主机菜单里，不在「远程」页上，命令行是 `kuai host list`。

```json
{"jsonrpc": "2.0", "id": 4, "method": "hosts.list", "params": {"hosts": "containers", "values": {}, "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 4, "result": {"hosts": [
  {"id": "web", "name": "web", "note": "nginx", "state": "on", "reach": {"id": "docker", "values": {"container": "web"}}}
]}}
```

- 不用 SSH 的写 `connect`：用自己的哪一种[连接方式](connect.md)，照样列在「远程」页。不要写密码：名单各端都看得到。

```json
{"jsonrpc": "2.0", "id": 5, "method": "hosts.list", "params": {"hosts": "containers", "values": {}, "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 5, "result": {"hosts": [
  {"id": "web", "name": "web", "note": "nginx", "state": "on", "connect": {"id": "docker", "values": {"container": "web"}}}
]}}
```

在名单里的编号是 `插件名.来源.id`，如 `tailscale-hosts.tailscale.nWeb`。

## 时限和出错

60 秒。报错时留着上次列的，用户看到「列出主机失败」和 `message`，下一次到时候再列。取不全（几个账号里有一个没登录）也报错，不要只给一部分：少了的会从名单上消失。

```json
{"jsonrpc": "2.0", "id": 3, "method": "hosts.list", "params": {"hosts": "tailscale", "values": {}, "by": {"lang": "zh-CN"}}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32004, "message": "Tailscale 未登录", "data": {"en": "Tailscale is not logged in"}}}
```

## 调试

```sh
kuai plugin call . hosts.list '{"hosts": "tailscale", "values": {}}'
kuai plugin dev .
kuai plugin hosts                                          # 现列一遍
kuai plugin hosts tailscale-hosts/tailscale tag=tag:server # 填设置，再列一遍
kuai plugin hosts tailscale-hosts/tailscale --user root    # 默认用户名；--key 是默认密钥
kuai ssh connect web
kuai plugin log tailscale-hosts -f
```
