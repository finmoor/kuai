会话在 Docker 容器中运行：程序只能读写仓库、自己的配置目录和另外挂载的目录。每次启动新建一个容器，退出后删除。

在新建会话、预设或定时任务中选择运行环境「Docker 容器」并填写镜像。镜像中须已安装要运行的程序，如 Claude Code：

```dockerfile
FROM node:22-bookworm
RUN npm install -g @anthropic-ai/claude-code
```

- 容器中的路径、用户与主机相同，登录沿用主机上的
- 默认网络连不到主机的 127.0.0.1；代理在本机时，网络填 `host`
- 主机的主目录不会整个带入，需要 `~/.npm` 等目录时写在「额外的挂载」
- 可限制内存和 CPU
- 支持 Docker 和 Podman
