# WebView2 加载器

Windows 版的 Kuai 用系统自带的 WebView2 显示网页（`crates/fr-webview`）。找运行库、启动它的那一小段
（`WebView2LoaderStatic.lib`）静态链接进 `kuai.exe`，不多带文件；浏览器本身不随包带。

- 来源：微软的 NuGet 包 `Microsoft.Web.WebView2` 1.0.3800.47，由 `webview2-com-sys` 0.39.1 带进来，
  两边的 `WebView2LoaderStatic.lib` 一样（SHA-256
  `89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8`）。
- 这里只放它的许可证全文，给 `tools/third-party-licenses.py` 用。

**更新**：升级 `webview2-com` 以后，照它带的 `x64/WebView2Loader.dll` 的版本号改这里和 `VENDORED` 里的
版本，从 nuget.org 取那一版的 `LICENSE.txt` 换掉 `LICENSE`；再跑一遍真开网页的测试：
`cargo test -p fr-webview -- --ignored`。
