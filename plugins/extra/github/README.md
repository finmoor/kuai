查看 GitHub 上的拉取请求、检查和评审，创建拉取请求。支持 github.com 和 GitHub Enterprise。

## 使用

此主机上的 GitHub CLI 已登录（`gh auth login`）时无需设置，直接使用它的登录。没有时填写访问令牌：

```
kuai forge set github.com token
```

GitHub Enterprise 先指定平台：

```
kuai forge set git.example.com token --forge github
```

令牌需要 `repo` 权限。细粒度令牌需要「Pull requests」的读写权限，以及「Checks」「Commit statuses」的读取权限。

一个提交最多显示 100 项检查。
