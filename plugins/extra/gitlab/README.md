查看 GitLab 上的合并请求、检查和评审，创建合并请求。支持 gitlab.com 和自行搭建的 GitLab。

## 使用

公开的项目无需登录即可查看。私有项目和创建合并请求需要登录：此主机上的 GitLab CLI 已登录（`glab auth login`）时直接使用它的登录，没有时填写访问令牌：

```
kuai forge set gitlab.com token
```

自行搭建的 GitLab 先指定平台：

```
kuai forge set git.example.com token --forge gitlab
```

令牌需要 `api` 权限；仅查看时 `read_api` 即可。

检查为提交最近一次流水线中的作业，最多 100 项。
