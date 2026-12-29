<div align="center">

<img src="crates/fr-app/assets/icon.png" width="72" height="72" alt="">

<h1>Kuai 筷子</h1>

<p><strong>面向 AI 编程的开源远程开发工具</strong><br>Windows · Linux · Android · Web</p>

<p>
  <a href="https://github.com/finmoor/kuai/releases/latest"><strong>下载 Kuai</strong></a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#连接与权限">连接与权限</a> ·
  <a href="CHANGELOG.md">更新记录</a> ·
  <a href="README.en.md">English</a>
</p>

</div>

用 Kuai 通过 SSH 打开远程主机上的 Git 仓库，直接运行 Claude Code 或 Codex。连接中断后，编程助手、构建和测试仍在主机上运行。

**无需在本机克隆仓库，就能逐行审查尚未提交的改动。** 在代码旁写批注，发回原会话，再选择哪些行进入提交。

![远程主机上的 Claude Code 正在汇报测试结果，侧栏列出其他仓库的会话和等待确认的发布任务](assets/screenshots/zh-CN/session-dark.png)

## 从一行改动继续对话

演示项目 Mochi 正在为用量图增加「按小时」选项。一个会话在 `mochi-api` 中修改接口，另一个在 `mochi-web` 中增加切换按钮。

两项接口测试均通过，但查询会跳过没有记录的时段。如果 10 点和 12 点的用量分别为 3 和 5，11 点没有记录，查询返回 `[3, 5]`，图表需要 `[3, 0, 5]`。

在「Git → 本地修改」中找到 `GROUP BY start`，点击行号旁的「添加批注」。如使用并排显示，先关闭并排。

<p align="center">
  <img src="assets/screenshots/zh-CN/review-dark.png" width="93%" alt="在 usage.ts 的 GROUP BY start 下方批注，要求为 11 点补零并增加测试。左侧的测试文件已暂存。">
</p>

打开批注列表，选择负责接口的会话，点击「填入会话」。Kuai 将各处批注连同文件路径、行号和对应代码整理成一条消息，由你确认后发送。

助手修改后，检查新增测试是否覆盖 `[3, 0, 5]`。选中改动行，按空格暂存，也可按块或按文件暂存。本机和远程仓库都支持分支比较、提交整理和冲突解决。

<details>
<summary><strong>直接编辑远程文件</strong></summary>

按住 Ctrl 点击终端中的仓库文件路径，即可跳到「文件」页的对应行。`Ctrl+S` 直接保存到主机。文件在编辑期间被其他程序修改时，Kuai 将在保存前提示。

![远程主机上的文件树与编辑器，光标位于用量接口的默认参数处](assets/screenshots/zh-CN/editor-dark.png)

使用本机编辑器时，可将主机目录映射为本机文件夹。Windows 需安装 [WinFsp](https://winfsp.dev/)，也可映射为盘符。Linux 需安装 `fuse3`。

</details>

## 在手机上确认命令

会话列表顶部的「发布 api 1.2.1」正在等待确认。通过安卓通知打开同一会话，查看完整命令，再批准或拒绝。也可以在手机上查看代码改动、回复问题或发送截图。

<p align="center">
  <img src="assets/screenshots/zh-CN/phone.png" width="610" alt="安卓版的会话列表、用量接口的回复和发布命令的确认卡片">
</p>

在桌面端「设置 → 手机 → 添加手机…」生成二维码。用安卓版扫描，核对两端确认码后允许配对。手机经 SSH 登录配对的电脑，再通过它访问其他主机。配对的电脑需要开启 SSH 服务并保持唤醒。

## 快速开始

桌面端需要 **Git 2.31 及以上版本**。在[下载页](https://github.com/finmoor/kuai/releases/latest)选择对应的安装包。

| 平台 | 安装包 |
| --- | --- |
| [Windows 10 / 11 x64](tools/package-readme.txt) | 运行 `*-setup.exe` 安装到当前用户目录，或完整解压 `.zip` 后运行 `Kuai\kuai.exe` |
| [Linux x86_64](tools/package-readme-linux.txt) | Ubuntu、Debian 选 `.deb`，其他发行版可用 `.AppImage` 或 `.tar.gz`。需要 glibc 2.35 及以上、Vulkan 和 X11 或 Wayland |
| 安卓 8.0 及以上，ARM64 | `.apk`，安装后[与电脑配对](#在手机上确认命令) |

1. **打开仓库。** 本机项目选择「添加本机仓库…」。远程项目先查看[同步范围](#连接与权限)，再从左上角主机菜单选择「添加主机…」，填写主机地址或 `~/.ssh/config` 中的别名。核对主机密钥指纹，连接后选择「打开仓库…」。
2. **选择程序。** 在主机管理页的「AI 程序」中安装并登录所需的助手。Kuai 支持 Claude Code、Codex、OpenCode、Antigravity CLI 和 pi，沿用各自的账号和额度。仅使用 Git、终端或编辑器时可跳过此步。
3. **开始工作。** 按 `Ctrl+Shift+N`，选择仓库和程序。首次使用建议将权限模式设为「每次询问」。输入任务后按 Enter。按 `Ctrl+1` 查看仓库改动。

同一会话可随时切换「对话」和「终端」。右侧「详情面板」列出当前目录、分支和 MCP 服务，也可以在此编辑 `CLAUDE.md`、`AGENTS.md` 等项目指令。

## 在终端中发起代码评审

在仓库目录中运行以下命令，使用已登录的 Codex 评审最近一次提交。新会话也会出现在桌面端，可直接追问。

```sh
kuai session new --chat codex --mode supervised "检查最近一次提交，指出最值得补充的一个测试。不要修改文件。"
```

在 Codex 会话中选择「转交」，可让 Claude Code 读取对话记录后复核，原会话仍保留。两者需要同时修改同一仓库时，分别选择「新工作树」，各用独立的目录和分支。

在「会话 → 定时任务」中，可安排每个工作日评审前一天的提交，也可在远程仓库有新提交时触发。任务按主机时区执行。[更多命令行示例](crates/kuaid/skill/SKILL.md)

## 连接与权限

Kuai 使用系统 OpenSSH 连接 x86_64 Linux 或 Windows 主机。主机需要 SSH 服务和 Git 2.31 及以上版本。首次连接时，Kuai 将常驻进程 `kuaid` 安装到登录用户的 `~/.kuai/`。无需 root、额外的对外端口或 Kuai 账号。

终端由 `kuaid` 托管。关闭桌面窗口后，只要主机保持唤醒、`kuaid` 正常运行，重新连接即可回到原会话。仅需 SSH 终端、传输文件或转发端口时，可使用「远程」页，目标主机无需安装 `kuaid`。

- **只添加可信主机。** 默认同步「远程」页的主机、密码和导入的私钥，以及插件、预设、通知渠道和托管平台设置，可能包含令牌。可在主机管理页的「同步」中按类别或主机关闭。已同步的数据保留。
- **发送前核对权限。** 用户和预设均未指定模式时，Claude Code 默认使用「完全访问」（root 下为「自动」），Codex 使用「自动」。终端程序和插件以登录用户身份运行，可能访问该用户的凭据和其他会话。

<details>
<summary><strong>在浏览器中访问</strong></summary>

网页访问默认关闭。在主机管理页的「网页」中开启后，点击「在浏览器中打开」。网页服务只监听主机的回环地址，Kuai 自动为远程主机转发端口。

如本机未安装 Kuai，先在主机上运行 `kuai web enable`。以下命令使用默认端口 `5824`，请将 `user@host` 替换为 SSH 登录目标，在本机执行。

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

保持连接，打开 `http://127.0.0.1:5824`。使用主机账号密码，或在主机上运行 `kuai web login` 生成一次性登录码。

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

从 Windows 连接 Linux 主机时，在启动桌面端前运行 `rustup target add x86_64-unknown-linux-musl` 和 `cargo build-kuaid`。要内嵌网页端，请先按 CI 的 web 步骤运行 `node web/scripts/all.mjs`，再编译 `kuaid`。

开发版默认使用独立配置。运行 `cargo test --workspace` 需要 Node.js 22 和 Python 3。另见[桌面端打包](.github/workflows/release.yml)和[安卓构建](.github/workflows/android.yml)。

</details>

---

[问题与建议](https://github.com/finmoor/kuai/issues) · [私下报告安全问题](https://github.com/finmoor/kuai/security/advisories/new)

Copyright © 2026 Finn · [GPL-3.0-or-later](LICENSE) · [插件 SDK（MIT）](plugins/sdk/LICENSE) · [Lucide（ISC）](https://lucide.dev/) · [Simple Icons（CC0）](https://simpleicons.org/)
