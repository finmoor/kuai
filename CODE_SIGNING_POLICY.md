# Code signing policy / 代码签名政策

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

Windows 版由 [SignPath.io](https://about.signpath.io/) 免费提供代码签名，证书由 [SignPath Foundation](https://signpath.org/) 签发。

## What is signed / 签名范围

- `kuai.exe` (the Kuai desktop client) and `kuaid.exe` (the Windows build of the `kuaid` host program), inside both Windows packages.
- The Windows installer `kuai-<version>-windows-x64-setup.exe`.

Everything signed is built from the source code in this repository by the [release workflow](.github/workflows/release.yml), on GitHub-hosted runners, when a version tag is pushed. Every signing request is approved by hand before it is signed. The Windows packages also contain Microsoft's ConPTY (`conpty.dll`, `OpenConsole.exe`, from `vendor/conpty`); these are upstream binaries and are not signed under this policy. The Linux packages are not code-signed; check them against the SHA-256 shown next to each file on the Releases page.

签名的是两个 Windows 包里的 `kuai.exe`（桌面客户端）和 `kuaid.exe`（Windows 版常驻程序），以及安装程序 `kuai-<版本>-windows-x64-setup.exe`。这些文件都由本仓库的[发版工作流](.github/workflows/release.yml)在 GitHub 托管的运行器上从源码编出，推版本标签时触发，每次签名都要人工批准。包里随带的微软 ConPTY（`conpty.dll`、`OpenConsole.exe`，见 `vendor/conpty`）是上游的程序，不在本政策下签名。Linux 包不做代码签名，可与 Releases 页面上各文件旁的 SHA-256 核对。

## Team roles / 团队角色

| Role / 角色 | Members / 成员 |
|---|---|
| Committers and reviewers / 提交者和审查者 | [finmoor](https://github.com/finmoor) |
| Approvers / 批准者 | [finmoor](https://github.com/finmoor) |

Changes from anyone outside this list, such as pull requests, are reviewed by a committer before they are merged. All members use multi-factor authentication for GitHub and SignPath.

名单之外的人提交的改动（例如 Pull Request）由提交者审查后才合并。所有成员的 GitHub 和 SignPath 账号都开启了多因素认证。

## Privacy policy / 隐私政策

Kuai does not collect usage data or telemetry and has no account or relay server of its own. It connects to other systems only in these cases:

- **Hosts you add.** Kuai connects to them over SSH, using your system's OpenSSH client, and uploads `kuaid` to them. Git commands you run (fetch, push and so on) talk to the remotes configured in your repositories.
- **Update checks.** Kuai asks GitHub (`api.github.com`) for the latest release shortly after it starts and every 6 hours, and downloads a new version from GitHub Releases only when you click to update. You can turn the automatic check off in Settings → About → "Check for updates automatically". GitHub's handling of these requests is covered by the [GitHub General Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
- **Actions you start.** For example, installing an AI assistant on a host from its vendor's official install script, or installing WinFsp or Git with winget. Those services' own terms and privacy policies apply.

Passwords and key passphrases stay on your computer, in the Windows Credential Manager or your Linux keyring. More detail is in the [Security](README.en.md#security) section of the README.

Kuai 不收集使用数据或遥测，没有自己的账号和中转服务器。它只在这几种情况下连接别的系统：

- **你添加的主机。** 经系统的 OpenSSH 客户端以 SSH 连接，并把 kuaid 上传过去；你执行的 git 操作（获取、推送等）连接仓库里配置的远程。
- **检查更新。** 启动后不久、之后每 6 小时向 GitHub（`api.github.com`）查询最新版本；点击升级时才从 GitHub Releases 下载。可在「设置 → 关于 → 自动检查更新」中关闭。GitHub 如何处理这些请求见 [GitHub General Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)。
- **你发起的操作。** 例如用厂商官方的安装脚本在主机上安装 AI 助手，或经 winget 安装 WinFsp、Git。这些服务适用它们各自的条款和隐私政策。

密码和私钥口令只保存在你的电脑上（Windows 凭据管理器或 Linux 的系统钥匙圈）。详见 README 的[安全](README.md#安全)一节。
