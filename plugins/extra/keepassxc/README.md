从 KeePassXC 数据库获取密码，不必保存在 Kuai 中。SSH 主机的密码和私钥口令、插件设置中的密码均可使用。

## 使用

1. 在建立连接的主机上安装 KeePassXC
2. 在插件设置中填写数据库的路径
3. 将密码设为取自「KeePassXC」中的条目：`kuai ssh secret set <主机> --from keepassxc/db --name <条目>`

未填写主密码时，使用时询问，10 分钟未使用后重新锁定。

- 只读取条目的「密码」字段
- 不支持需要 YubiKey 的数据库
