从 1Password 获取密码，不必保存在 Kuai 中。SSH 主机的密码和私钥口令、插件设置中的密码均可使用。

## 使用

1. 在建立连接的主机上安装 1Password 命令行工具 `op`
2. 登录：在 1Password 应用的「开发者」设置中允许与命令行工具集成，或在插件设置中填写服务账号令牌
3. 将密码设为取自「1Password」中的条目：`kuai ssh secret set <主机> --from onepassword/op --name <条目>`

经应用登录时，每次使用需在应用中确认；无人操作时也要获取的，请填写服务账号令牌。
