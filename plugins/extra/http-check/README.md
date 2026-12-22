为定时任务添加任务种类「检查网址」：访问一个网址，状态码不符、响应中没有指定的文字、超过时限的，本次运行失败，并发送通知。

## 使用

新建定时任务，任务种类选择「检查网址」，填写网址。命令行：

```sh
kuai task add --name 首页 --job "http-check/http url=https://example.com has=Example" --schedule hourly --enabled yes
```

网址跳转时检查跳转后的结果；状态码填写 3xx 时不跳转。响应超过 10 MB 的只查找前 10 MB。
