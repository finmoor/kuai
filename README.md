<img align="right" src="crates/fr-app/assets/icon.png" width="84" height="84" alt="">

# Kuai 筷子

[English](README.en.md) · [下载](#下载) · [连接开发机](#连接开发机) · [第一次提交](#第一次提交) · [手机和浏览器](#手机和浏览器) · [命令行](#命令行) · [更新记录](CHANGELOG.md)

**在服务器上运行 Claude Code 或 Codex，在桌面上逐行审查改动。** Kuai 把 AI 对话、终端、Git 和文件编辑器放在同一个窗口里。可以直接打开本机仓库，也可以通过 SSH 直连开发机。无需注册 Kuai 账号。

出门前让助手给接口加个参数、补上测试。合上笔记本，任务继续在开发机上跑。重新连接后，打开会话看结果，切到 Git 页暂存想保留的几行。还有要改的地方，直接在代码旁写批注，发回原会话。

![在同一远程仓库里切换会话、Git 和文件页](assets/screenshots/zh-CN/hero.png)

<sub>截图使用演示数据。3.2 调整了会话侧栏和提交详情的布局。</sub>

## 下载

[最新正式版](https://github.com/finmoor/kuai/releases/latest) · [3.2 更新记录](CHANGELOG.md#320)

| 系统 | 3.2.0 安装包 | 安装和启动 |
| --- | --- | --- |
| Windows 10 / 11 x64 | [安装程序](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-windows-x64-setup.exe) · [ZIP](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-windows-x64.zip) | 安装到当前用户目录，从开始菜单打开。ZIP 版完整解压后运行 `Kuai\kuai.exe`。 |
| Ubuntu / Debian x86_64 | [DEB](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai_3.2.0_amd64.deb) | 在下载目录运行 `sudo apt install ./kuai_3.2.0_amd64.deb`，从应用菜单打开。 |
| 其他 Linux x86_64 | [AppImage](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-linux-x64.AppImage) · [tar.gz](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-linux-x64.tar.gz) | 给 AppImage 加上执行权限后运行，或完整解压 tar.gz 后运行 `./Kuai/kuai`。 |
| 安卓 8.0 及以上，ARM64 | [APK](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-android-3.2.0.apk) | 安装后[与电脑配对](#手机和浏览器)。 |

桌面端需要 **Git 2.31 及以上版本**，用 `git --version` 检查。Linux 桌面还需要 glibc 2.35 及以上、X11 或 Wayland，以及支持 Vulkan 的显卡驱动。Windows 安装程序未签名，可在[发布页](https://github.com/finmoor/kuai/releases/tag/v3.2.0)核对下载文件的 SHA-256。

## 连接开发机

**本机仓库**　在欢迎页点「添加本机仓库…」，或直接[新建一个练习项目](#第一次提交)。

**远程仓库**　电脑上需要 OpenSSH 客户端（`ssh -V`）。开发机需运行 x86_64 Linux 或 Windows，开启 SSH 服务，装好 Git 2.31 及以上版本。只添加可信主机，先了解[哪些凭据会同步](#权限与同步)。

1. 点左上角主机菜单 →「添加主机…」。填入地址、端口和用户名，选择密码或密钥，点「连接」。地址也可用 `~/.ssh/config` 中的别名。
2. 首次连接时，通过主机控制台或管理员核对密钥指纹。确认后，Kuai 经 SSH 把随包提供的常驻进程 `kuaid` 装到登录用户的 `~/.kuai/` 并启动。无需 root，也不用另开对外端口。
3. 点「打开」，在「仓库」中选「打开仓库…」或「克隆…」。在开发机上安装项目依赖和要用的 AI 程序。只要开发机保持唤醒、`kuaid` 仍在运行，关掉桌面窗口或 SSH 断线都不会中断远程任务。

只需要 SSH 终端、传文件或转发端口时，用「远程」页即可。目标机器无需安装 `kuaid`。

## 第一次提交

试着让 Git 忽略项目根目录的 `logs/`，同时保留 `docs/logs/` 里的示例。在本机装好 Kuai 和 Git 就能完成。

1. **建空仓库。** 在欢迎页点「新建项目…」，填入 `kuai-demo`，选好位置，点「创建并打开」。已有窗口可从主机菜单进入「管理本机… → 仓库」新建项目。
2. **写一条规则。** 在「文件」页点「新建文件…」，命名为 `.gitignore`，写入一行 `/logs/`，按 `Ctrl+S` 保存。也可以把这一步交给 AI。

   在「管理本机… → AI 程序」安装并登录 Claude Code 或 Codex（安装 Codex 需要 npm）。按 `Ctrl+Shift+N` 新建会话，选 `kuai-demo`、对应的程序和「对话」。先核对[权限模式](#权限与同步)，初次使用建议选「每次询问」。输入下面这段话，按 Enter。

   > 只在仓库根目录新建 .gitignore，忽略根目录的 logs/，保留 docs/logs/ 里的示例。告诉我写了哪条规则，不要暂存或提交。

3. **验证规则。** 按 `Ctrl+Shift+N`，选择同一仓库和「终端」预设，按 Enter。运行下面的命令，两个文件都无需实际创建。

   ```sh
   git check-ignore -v logs/run.txt docs/logs/sample.txt
   ```

   预期只有一行输出，显示 `logs/run.txt` 匹配了 `.gitignore` 中的 `/logs/`。如果两条路径都出现，检查输出里的规则。少了开头的斜杠，`logs/` 就会匹配任意层级的同名目录。

4. **审查并提交。** 打开「Git → 本地修改」（`Ctrl+1`），点 `.gitignore` 检查内容。在文件列表中按空格暂存，确认「已暂存」里只有这个文件。填入提交说明「忽略项目根目录的日志」，按 `Ctrl+Enter`。到「所有提交」（`Ctrl+2`）选中这次提交，在「改动」中核对新增的规则。

<details>
<summary>Git 提示缺少姓名或邮箱时怎么办？</summary>

在 `kuai-demo` 的终端里运行下面两行，再回到 Git 页提交。这个示例身份只用于练习仓库。

```sh
git config user.name "Demo"
git config user.email "demo@example.invalid"
```

</details>

## 从对话到代码审查

| 在会话里查看接口改动和测试结果 | 在 Git 页挑出要提交的行 |
| --- | --- |
| ![Claude Code 给用量接口增加按小时汇总的选项](assets/screenshots/zh-CN/chat.png) | ![测试文件已暂存，正在选择实现中的几行](assets/screenshots/zh-CN/changes.png) |

### 跟进会话

- **接着上次的工作。** Kuai 内置对 Claude Code、Codex、OpenCode、Antigravity CLI 和 pi 的支持。在主机上另行安装程序，按需登录。对话和[原生终端](assets/screenshots/zh-CN/terminals.png)共用一个会话，可直接粘贴截图、拖入文件。在对话中输入 `/resume`（OpenCode 也可用 `/sessions`），按标题、目录或分支搜索，预览后恢复。
- **核对项目设置。** 展开右侧「详情面板」，核对主机、目录和分支，查看 MCP 服务，编辑 `CLAUDE.md`、`AGENTS.md` 等指令。用 Claude Code 时还可管理记忆、重连 MCP 服务，点开上下文用量查看明细。
- **并行开发。** 给同一仓库里的不同会话选「新工作树」，各用一个目录和分支，[并排查看进度](assets/screenshots/zh-CN/split.png)。点开 Claude Code 或 OpenCode 的子任务，可单独发消息、传文件或停止该任务。Codex 工作时提出的问题可以先答一部分，稍后再补。
- **定时运行。** 在「会话 → 定时任务」里安排每个工作日跑测试，或在远程仓库有新提交时启动评审。任务按主机时区执行，可为每次运行新建工作树，在运行记录中查看各步输出。

### 逐行审查

1. 点会话右侧「改动」旁的「提交」，进入「Git → 本地修改」审查差异。这里可以按文件、按块或按行暂存。
2. 需要助手再改几处时，关闭并排显示，把鼠标移到行号上，点「添加批注」。从上方批注列表选会话，点「填入会话」。Kuai 把批注和对应位置合成一条消息，由你检查后发送。
3. 想自己改时，按住 Ctrl 单击终端中的仓库文件路径，跳到[文件页](assets/screenshots/zh-CN/files.png)对应行。要用本机编辑器，可把远程目录映射到本机。Windows 需要 [WinFsp](https://winfsp.dev/)，Linux 需要 `fuse3`，只能映射到文件夹。
4. 提交后，在「所有提交」上方选一条记录，下方可切换「提交」「改动」「全部文件」。推送前可以[比较分支](assets/screenshots/zh-CN/compare.png)、[整理提交](assets/screenshots/zh-CN/curate.png)。误重置分支时，用「找回提交」从旧位置新建分支。

<details>
<summary>常用快捷键</summary>

| 默认按键 | 操作 |
| --- | --- |
| `Ctrl+P` | [快速打开](assets/screenshots/zh-CN/palette.png)仓库、命令、分支或文件 |
| `Ctrl+Shift+N` | 新建会话 |
| <kbd>Ctrl</kbd> + <kbd>&#96;</kbd> | 在当前仓库的会话和之前的页面之间切换 |
| `Ctrl+Shift+E` | 打开文件页 |
| `Ctrl+Shift+V` | 在文件页切换 Markdown 源文和预览 |
| `Ctrl+1` / `Ctrl+2` | 切换到本地修改 / [所有提交](assets/screenshots/zh-CN/git-light.png) |
| 空格 | 在文件列表或差异中暂存或取消暂存所选内容 |
| `Ctrl+Enter` | 在提交说明、文件列表或差异中提交 |

在「设置 → 快捷键」查看和修改键位。焦点在终端时，大多数按键交给正在运行的程序。

</details>

## 手机和浏览器

**安卓版**通过 SSH 登录配对的电脑，再经它访问其他主机。电脑要开启 SSH 服务并保持唤醒。跨网络连接可配置跳板机。

在电脑版「设置 → 手机 → 添加手机…」确认连接地址，点「生成二维码」。用安卓版扫描，核对两端确认码后在电脑上点「允许」。二维码含临时密钥，请勿分享。配对后可在手机上看改动、批准或拒绝命令，拍照或发文件给助手。

<p align="center"><img src="assets/screenshots/zh-CN/phone.png" width="680" alt="安卓版的会话列表、对话和待批准的命令"></p>

**网页访问**默认关闭。在主机管理页的「网页」中开启，点「在浏览器中打开」。`kuaid` 只监听主机的回环地址，访问远程主机时 Kuai 会通过 SSH 转发端口。

<details>
<summary>从没有安装 Kuai 的电脑访问</summary>

在已有 `kuaid` 的主机上运行 `kuai web enable`，记下显示的端口。下面用默认端口 `5824`，把 `user@host` 换成你的 SSH 登录目标。在电脑上运行并保持连接。

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

浏览器打开 `http://127.0.0.1:5824`，用主机账号密码登录，或在主机上运行 `kuai web login` 生成一次性登录码。用完按 `Ctrl+C` 结束转发。要关闭网页访问，在主机上运行 `kuai web disable`。

</details>

## 命令行

`kuai` 和桌面端操作同一批会话。先列出会话，把 `t3` 换成实际编号，`dev` 换成已添加的主机名。

```sh
kuai session list
kuai session capture t3 -n 20
kuai --host dev repo status --json
```

第二条命令读取最近 20 条对话消息或终端当前画面的最后 20 行。第三条列出开发机上各仓库的分支和改动情况。运行 `kuai help session capture` 查看选项，更多示例见[命令行参考](crates/kuaid/skill/SKILL.md)。

## 权限与同步

- **AI 权限。** 新建对话时，如果你和预设都没指定模式，Claude Code 优先用「完全访问」（root 下用「自动」），Codex 用「自动」。发出首条消息前请核对模式说明。
- **主机权限。** 终端程序和插件以登录用户的身份运行，可能使用该用户的凭据，或通过 `kuai` 操作其他会话。工作树只分开代码目录。开启 ssh-agent 转发后，主机上的程序还能在连接期间借用本机密钥进行认证。
- **跨主机同步。** Kuai 默认同步「远程」页的主机、密码和导入的私钥，以及插件、预设、通知渠道和托管平台设置，可能包含令牌。在主机管理页的「同步」中可按类别或主机关闭，已同步的内容会保留。仓库、工作区和定时任务留在各自主机上。
- **重启和关闭。** 在主机管理页的「常驻进程」中重启 `kuaid` 会保留会话。关闭它会结束运行中的终端，AI 会话转为休眠。Windows 通知区图标可查看等待确认的会话。

## 插件与开发

GitHub、GitLab 集成和 Office、Jupyter 笔记本预览随 Kuai 提供。在主机管理页的「插件 → [插件库](assets/screenshots/zh-CN/plugins.png)」可添加其他 AI 程序、Docker 运行环境和连接方式。只启用可信插件。参见[官方插件源](https://github.com/finmoor/kuai-plugins-official)和[插件开发文档](plugins/README.md)。

<details>
<summary>从源码构建</summary>

桌面端用 Rust 和 GPUI 编写。请安装稳定版 Rust。Windows 需要 MSVC 和 Visual Studio 的「使用 C++ 的桌面开发」工具，Linux 依赖见 [CI 工作流](.github/workflows/ci.yml)。在仓库根目录运行以下命令，开发版默认使用独立配置。

```sh
git submodule update --init
cargo build --release -p kuaid
cargo run --release -p fr-app
```

- 从 Windows 连接 Linux 主机前，先运行 `rustup target add x86_64-unknown-linux-musl` 和 `cargo build-kuaid`，再启动桌面端。
- 要内嵌网页端，按 [CI](.github/workflows/ci.yml) 的 web 步骤准备 Node.js 22、`wasm32-unknown-unknown` 和匹配的 `wasm-bindgen-cli`。在编译 `kuaid` 前运行 `node web/scripts/all.mjs`。
- 用 `cargo test --workspace` 运行测试。插件测试还需要 Node.js 22 和 Python 3。
- [Windows 打包](tools/package.ps1) · [Linux 打包](tools/package-linux.sh) · [安卓构建](.github/workflows/android.yml) · [发版流程](.github/workflows/release.yml)

</details>

[Windows 使用说明](tools/package-readme.txt) · [Linux 安装与更新](tools/package-readme-linux.txt) · [提交问题或建议](https://github.com/finmoor/kuai/issues) · [私下报告安全问题](https://github.com/finmoor/kuai/security/advisories/new)

## 许可证

Copyright © 2026 Finn。Kuai 采用 [GPL-3.0-or-later](LICENSE)，插件 SDK 采用 [MIT](plugins/sdk/LICENSE)。界面图标来自 [Lucide](https://lucide.dev/)（ISC），系统标志来自 [Simple Icons](https://simpleicons.org/)（CC0）。第三方库许可见桌面发布包中的 `THIRD-PARTY-LICENSES.txt`。
