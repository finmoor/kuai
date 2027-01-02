# MCP 服务

插件自带的 MCP 服务：启用插件后进 Kuai 的 MCP 清单，由 Kuai 启动的各家 AI 程序都能用它的工具。用户照样按程序、按项目开关，停用插件就没有了。只要声明，不用另外写消息。

想让一家 AI 程序带上清单里的服务，见 [带上 MCP 服务和项目](carry.md)。

让用户自己搜、自己加的，做成[目录](catalog.md)。想知道用户加了哪些，问 [`host.mcp.list`](protocol.md#hostmcplisthostskilllist)。

外挂插件：[`team-kit`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/team-kit)，团队用的一组 MCP 服务。

## 清单

```toml
[[mcp]]
id = "docs"                              # 小写字母、数字、-、_
name = "内部文档"
name_en = "Internal docs"
run = ["node", "docs-mcp.js"]            # 在插件目录里运行，标准输入输出上说 MCP
env = { DOCS_TOKEN = "{setting:token}" } # 环境变量；{setting:名字} 换成插件设置里填的

[[mcp]]
id = "deploy"
name = "Deploy"
url = "https://mcp.example.com/deploy"   # 网址型的，写了 url 就不写 run
env = { Authorization = "Bearer {setting:token}" }   # 网址型的是请求头

[[setting]]
id = "token"
label = "令牌"
kind = "secret"
required = true
```

- `os`：哪几种系统的主机上有，不写是都有。
- 它是单独的一个进程，不经 `initialize`，收不到插件的设置：要用的写进 `env`。密码类的不出现在程序的配置和命令行里。
- 在运行环境（容器）里的会话用不了 `run` 的，网址型的可以。

## 消息

没有。Kuai 照 MCP 协议把它交给 AI 程序。

## 时限和出错

- 哪个会话要用就起一个，会话结束时结束。启动用的时间算在 AI 程序自己的时限里，尽快回 `initialize`。
- 起不来的，「设置」的「MCP」页点「检查连接」看原因。

## 调试

```sh
kuai plugin dev .
kuai mcp list
kuai mcp check docs             # 连一次，列出工具
```
