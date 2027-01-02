<div align="center">

<img src="crates/fr-app/assets/icon.png" width="72" height="72" alt="">

<h1>Kuai</h1>

<p><strong>面向 AI 编程的开源远程开发工具</strong><br>Windows · Linux · Android · Web</p>

<p>
  <a href="https://github.com/finmoor/kuai/releases/latest"><strong>下载 Kuai</strong></a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#连接与权限">连接与权限</a> ·
  <a href="CHANGELOG.zh-CN.md">更新记录</a> ·
  <a href="README.md">English</a>
</p>

</div>

用 Kuai 通过 SSH 打开远程主机上的 Git 仓库，直接运行 Claude Code 或 Codex。连接中断后，编程助手、构建和测试仍在主机上运行。

**无需在本机克隆仓库，就能逐行审查尚未提交的改动。** 在代码旁写批注，发回原会话，再选择哪些行进入提交。

![远程主机上的 Claude Code 正在汇报测试结果，侧栏列出其他仓库的会话和等待确认的发布任务](assets/screenshots/zh-CN/session-dark.png)

## 从一行改动继续对话

演示项目 Mochi 正在为用量图增加「按小时」选项。一个会话在 `mochi-api` 中修改接口，另一个在 `mochi-web` 中增加切换按钮。

两项接口测试均通过，但查询会跳过没有记录的时段。假设 10 点和 12 点的用量分别为 3 和 5，11 点没有记录。按时间顺序读取 `buckets` 中的 `units`，得到 `[3, 5]`。图表需要 `[3, 0, 5]`。

在 `dev-server` 上，从「Git → 本地修改」打开 `usage.ts`。如果正在并排查看，先关闭「并排」。将鼠标移到第 40 行的 `GROUP BY start`，点击行号旁的「添加批注」。

<p align="center">
  <img src="assets/screenshots/zh-CN/review-dark.png" alt="dev-server 上的 usage.ts 第 40 行。GROUP BY start 下方的批注要求为 11 点补零，并增加回归测试。">
</p>

点击 Git 页顶栏的「批注 1」，选择负责接口的会话，再点击「填入会话」。Kuai 将各处批注连同文件路径、行号和对应代码整理成一条消息，由你确认后发送。

助手修改后，检查新增测试是否覆盖 `[3, 0, 5]`。选中改动行，按空格暂存，也可按块或按文件暂存。本机和远程仓库都支持分支比较、提交整理和冲突解决。

<details>
<summary><strong>直接编辑远程文件</strong></summary>

按住 Ctrl 点击终端中的仓库文件路径，即可跳到「文件」页的对应行。`Ctrl+S` 直接保存到主机。文件在编辑期间被其他程序修改时，Kuai 将在保存前提示。

![远程主机上的 usage.ts，光标位于 granularity 的默认值 day 处](assets/screenshots/zh-CN/editor-dark.png)

使用本机编辑器时，可将主机目录映射为本机文件夹。Windows 需安装 [WinFsp](https://winfsp.dev/)，也可映射为盘符。Linux 需安装 `fuse3`。

</details>

## 在手机上确认命令

会话列表顶部的「发布 api 1.2.1」正在等待确认。从安卓通知进入这个会话，核对命令中的部署目标 `mochi-api` 和镜像版本 `1.2.1`，再选择批准或拒绝。

<p align="center">
  <img src="assets/screenshots/zh-CN/approval-dark.png" width="356" alt="安卓端的发布会话。确认卡片显示完整的 kubectl 命令，下方有拒绝和批准按钮。">
</p>

切回 `mochi-api`，还可以在手机上[查看助手的完整回复和文件改动](assets/screenshots/zh-CN/usage-light.png)，继续追问或发送截图。

首次配对时，在桌面端「设置 → 手机 → 添加手机…」生成二维码，用安卓版扫描。核对两端的确认码后允许配对。二维码含临时密钥，请勿分享。

手机通过 SSH 登录配对的电脑，再经由这台电脑访问其他主机。电脑需要开启 SSH 服务并保持唤醒。无法直连时，可在「设置 → 手机」中调整连接地址或配置跳板机。

## 快速开始

在[下载页](https://github.com/finmoor/kuai/releases/latest)选择安装包。桌面端需要 **Git 2.31 及以上版本**，请在终端运行 `git --version` 确认 Git 在 `PATH` 中。连接远程主机还需要本机的 OpenSSH 客户端，可用 `ssh -V` 检查。

| 平台 | 安装包 |
| --- | --- |
| [Windows 10 / 11 x64](tools/package-readme.txt) | 运行 `*-setup.exe` 安装到当前用户目录，或完整解压 `.zip` 后运行 `Kuai\kuai.exe` |
| [Linux x86_64](tools/package-readme-linux.txt) | 需要 glibc 2.35 及以上、Vulkan 和 X11 或 Wayland。Ubuntu、Debian 可用包管理器安装 `.deb`。也可为 `.AppImage` 添加执行权限后运行，或完整解压 `.tar.gz` 后运行 `./Kuai/kuai` |
| 安卓 8.0 及以上，ARM64 | `.apk`，安装后[与电脑配对](#在手机上确认命令) |

Kuai 默认跟随系统语言，网页端跟随浏览器语言。桌面端和网页端可在「设置 → 常规 → 界面语言」中切换。安卓 13 及以上版本可在系统设置中单独选择应用语言。

> **首次连接前，请确认同步范围。** Kuai 的各台主机共用一份主机名单，并默认同步「远程」页保存的主机、密码和导入的私钥。插件、预设、通知渠道和托管平台设置也会同步，其中可能包含令牌。只添加可信主机。
>
> 如需让「远程」页的资料只留在本机，请先启动桌面端。**添加主机前**，在本机终端运行 `kuai sync off ssh`。这条命令对所有主机生效，只关闭这一类同步。其他类别见 `kuai help sync off`。

1. **打开仓库。** 本机项目选择「添加本机仓库…」。远程项目从左上角主机菜单选择「添加主机…」，填写主机地址或 `~/.ssh/config` 中的别名。核对主机密钥指纹，连接后选择「打开仓库…」。
2. **加入其他电脑。** 在新电脑上选择「加入已有主机」，输入已有主机的「添加主机…」中生成的加入码，主机、插件、预设和设置随即同步。自行添加的主机默认不能连接其他主机，可打开「可连接其他主机」。
3. **安装并登录助手。** 从左上角主机菜单选择仓库所在的主机，如「管理本机…」或「管理 dev-server…」。在「AI 程序」中安装 Claude Code、Codex、OpenCode、Antigravity CLI 或 pi，按需点击「登录…」，沿用各自的账号和额度。仅使用 Git、终端或编辑器时可跳过此步。
4. **开始工作。** 按 `Ctrl+Shift+N`，选择仓库和程序。若程序支持，首次使用建议选择「每次询问」。输入任务后按 Enter，按 `Ctrl+1` 查看仓库改动。

同一会话可随时切换「对话」和「终端」。右侧「详情面板」列出当前目录、分支和 MCP 服务，也可以在此编辑 `CLAUDE.md`、`AGENTS.md` 等项目指令。

## 在终端中发起代码评审

在仓库所在的主机上，打开仓库目录中的终端。运行以下命令，让已登录的 Codex 评审最近一次提交。新会话也会出现在桌面端，可直接追问。

```sh
kuai session new --chat codex --mode supervised "检查最近一次提交，指出最值得补充的一个测试。不要修改文件。"
```

如果终端找不到 `kuai`，可使用完整路径。Linux 为 `~/.kuai/bin/kuai`，Windows 为 `%USERPROFILE%\.kuai\bin\kuai.exe`。

在 Codex 会话中选择「转交」，可让 Claude Code 读取对话记录后复核，原会话仍保留。两者需要同时修改同一仓库时，分别选择「新工作树」，各用独立的目录和分支。

在「会话 → 定时任务」中，可安排每个工作日评审前一天的提交，也可在远程仓库有新提交时触发。新任务默认按「我的时区」执行，也可改为主机时区。[更多命令行示例](crates/kuaid/skill/SKILL.md)

## 连接与权限

Kuai 使用系统 OpenSSH 连接 x86_64 Linux 或 Windows 主机。主机需要 SSH 服务和 Git 2.31 及以上版本。首次连接时，Kuai 将常驻进程 `kuaid` 安装到登录用户的 `~/.kuai/`。无需 root、额外的对外端口或 Kuai 账号。

`kuaid` 托管终端。只要主机保持唤醒、常驻进程正常运行，退出桌面端后仍可重连原会话。仅需 SSH 终端、传输文件或转发端口时，可使用「远程」页，目标主机无需安装 `kuaid`。

- **调整同步范围。** [首次连接前](#快速开始)可用命令行关闭指定类别。连接后可在主机管理页的「同步」中按类别或主机关闭，已有副本会保留。
- **发送前核对权限。** 用户和预设均未指定模式时，Claude Code 默认使用「完全访问」（root 下为「自动」），Codex 使用「自动」。终端程序和插件以登录用户身份运行，可能访问该用户的凭据和其他会话。

<details>
<summary><strong>在浏览器中访问</strong></summary>

网页访问默认关闭。在主机管理页的「网页」中开启后，点击「在浏览器中打开」。开启网页访问会让 `kuaid` 保持运行，并尝试设置开机启动。

网页服务只监听主机的回环地址。访问远程主机时，Kuai 默认通过 SSH 转发端口。如已配置外部地址，Kuai 直接打开该地址。

如本机未安装 Kuai，先在主机上运行 `kuai web enable`。以下命令使用默认端口 `5824`，请将 `user@host` 替换为 SSH 登录目标，在本机执行。

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

保持连接，打开 `http://127.0.0.1:5824`。使用主机账号密码，或在主机上运行 `kuai web login` 生成一次性登录码。关闭网页访问可在主机上运行 `kuai web disable`。

</details>

## 开发与扩展

在主机管理页的「插件 → 插件库」中，可安装支持 Docker、VNC 等功能的[官方插件](https://github.com/finmoor/kuai-plugins-official)。也可以用任意语言[编写插件](plugins/README.md)，为 Kuai 添加编程助手、文件预览、通知渠道或定时任务步骤。

<details>
<summary><strong>从源码运行桌面端</strong></summary>

桌面端基于 Rust 和 GPUI。请安装稳定版 Rust 工具链。Windows 需要 MSVC 和 Visual Studio 的「使用 C++ 的桌面开发」工具，Linux 依赖见 [CI](.github/workflows/ci.yml)。

```sh
git submodule update --init
cargo build --release -p kuaid
cargo run --release -p fr-app
```

以上命令只构建当前系统的 `kuaid`。跨系统连接时，请在启动桌面端前准备目标系统的版本。

- 从 **Windows 连接 Linux** 时，运行 `rustup target add x86_64-unknown-linux-musl` 和 `cargo build-kuaid`。
- 从 **Linux 连接 Windows** 时，按 [Linux 打包脚本](tools/package-linux.sh)的目录结构，将 Windows 版 `kuaid.exe`、`conpty.dll` 和 `OpenConsole.exe` 放在桌面端可执行文件旁的 `kuaid/x86_64-pc-windows-msvc/` 中。

要内嵌网页端，请先按 CI 的 web 步骤运行 `node web/scripts/all.mjs`，再编译 `kuaid`。

开发版默认使用独立配置。运行测试需安装 Node.js 22、Python 3 和 [cargo-nextest](https://nexte.st)：`node tools/check.mjs` 只测改动的部分，`node tools/check.mjs all` 测全部。另见[桌面端打包](.github/workflows/release.yml)和[安卓构建](.github/workflows/android.yml)。

</details>

---

[问题与建议](https://github.com/finmoor/kuai/issues) · [私下报告安全问题](https://github.com/finmoor/kuai/security/advisories/new)

Copyright © 2026 Finn · [GPL-3.0-or-later](LICENSE) · [插件 SDK（MIT）](plugins/sdk/LICENSE) · [Lucide（ISC）](https://lucide.dev/) · [Simple Icons（CC0）](https://simpleicons.org/)
