<img align="right" src="crates/fr-app/assets/icon.png" width="84" height="84" alt="">

# Kuai

[简体中文](README.md) · [Download](#download) · [Connect a host](#connect-a-host) · [Your first commit](#your-first-commit) · [Phone and browser](#phone-and-browser) · [CLI](#command-line) · [Changelog](CHANGELOG.md)

**Run Claude Code or Codex on your server. Review the changes line by line on your desktop.** Kuai brings AI chat, a terminal, Git and a file editor into one window. Open a local repository or connect to your own machine over SSH. No Kuai account required.

Ask your assistant to add an API parameter and write tests before you head out. Close your laptop and the job keeps running on the server. When you reconnect, open the same session to see the results. Switch to Git, stage the lines you want to keep and send notes on the rest back to the assistant.

![Switching between Sessions, Git and Files in the same remote repository](assets/screenshots/en/hero.png)

<sub>Screenshots use demo data. The session sidebar and commit details have changed in 3.2.</sub>

## Download

[Latest stable release](https://github.com/finmoor/kuai/releases/latest) · [3.2 release notes in Chinese](CHANGELOG.md#320)

| Platform | 3.2.0 packages | Install and launch |
| --- | --- | --- |
| Windows 10 / 11 x64 | [Installer](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-windows-x64-setup.exe) · [ZIP](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-windows-x64.zip) | Install for the current user and open Kuai from the Start menu. For the ZIP, extract the entire archive and run `Kuai\kuai.exe`. |
| Ubuntu / Debian x86_64 | [DEB](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai_3.2.0_amd64.deb) | Run `sudo apt install ./kuai_3.2.0_amd64.deb` in the download directory and open Kuai from the app menu. |
| Other Linux x86_64 | [AppImage](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-linux-x64.AppImage) · [tar.gz](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-3.2.0-linux-x64.tar.gz) | Make the AppImage executable and run it, or extract the entire tarball and run `./Kuai/kuai`. |
| Android 8.0 or later, ARM64 | [APK](https://github.com/finmoor/kuai/releases/download/v3.2.0/kuai-android-3.2.0.apk) | Install the APK and [pair with your computer](#phone-and-browser). |

The desktop app needs **Git 2.31 or later**. Run `git --version` to check. Linux desktops also need glibc 2.35 or later, X11 or Wayland, and a Vulkan driver. The Windows installer is unsigned. You can verify its SHA-256 digest against the [release page](https://github.com/finmoor/kuai/releases/tag/v3.2.0).

## Connect a host

**Working locally?** Choose **Add local repository…** on the welcome screen or [create a practice project](#your-first-commit).

**Working over SSH?** Check for an OpenSSH client on your computer with `ssh -V`. The development host needs x86_64 Linux or Windows, a running SSH server and Git 2.31 or later. Only add hosts you trust. Check [which credentials sync](#permissions-and-sync) before connecting.

1. Open the host menu in the top left and choose **Add host…**. Enter the address, port and username, choose password or key authentication and click **Connect**. You can also use an alias from `~/.ssh/config`.
2. On the first connection, verify the host key fingerprint through the server console or with the administrator. Once you confirm, Kuai uploads its bundled daemon, `kuaid`, over SSH and starts it under `~/.kuai/` on the host. It needs no root access or extra inbound port.
3. Click **Open**, then choose **Open repository…** or **Clone…** under **Repositories**. Install project dependencies and any AI tools on that host. Remote jobs survive a closed window or a dropped SSH connection as long as the host stays awake and `kuaid` keeps running.

For an SSH terminal, file transfers or port forwarding alone, use the **Remote** page. The target machine doesn't need `kuaid`.

## Your first commit

Ignore the `logs/` directory at the project root while keeping the examples in `docs/logs/`. You can do this locally with just Kuai and Git.

1. **Create an empty repository.** On the welcome screen, choose **New project…**, enter `kuai-demo`, choose a location and click **Create and open**. If you already have a project open, use the host menu to go to **Manage this computer… → Repositories**.
2. **Write a rule.** In **Files**, click **New file…**, name it `.gitignore`, enter `/logs/` on its own line and press `Ctrl+S`. Or ask an assistant to do this step.

   Under **Manage this computer… → AI programs**, install Claude Code or Codex and sign in. Kuai uses npm to install Codex. Press `Ctrl+Shift+N` to start a session, choose `kuai-demo`, your assistant and **Chat**. Check the [permission mode](#permissions-and-sync) first. Try **Ask every time** for this exercise. Enter the following message and press Enter.

   > Create only a .gitignore file at the repository root. Ignore the top-level logs/ directory but keep the examples in docs/logs/. Show me the rule you wrote. Leave the file unstaged and uncommitted.

3. **Test the rule.** Press `Ctrl+Shift+N`, select the same repository and the **Terminal** preset, then press Enter. Run this command even if neither file exists.

   ```sh
   git check-ignore -v logs/run.txt docs/logs/sample.txt
   ```

   You should see one line showing that `logs/run.txt` matched the `/logs/` rule in `.gitignore`. If both paths appear, check the matching rules in the output. Without the leading slash, `logs/` matches directories at any depth.

4. **Review and commit.** Open **Git → Local changes** (`Ctrl+1`) and click `.gitignore` to inspect it. Press Space in the file list to stage it. Make sure it's the only file under **Staged**, enter “Ignore logs at the project root” and press `Ctrl+Enter`. Select your new commit in **All commits** (`Ctrl+2`) and open **Changes** to check the rule.

<details>
<summary>What if Git asks for a name or email address?</summary>

Run these commands in the `kuai-demo` terminal, then return to Git and commit. This example identity applies only to the practice repository.

```sh
git config user.name "Demo"
git config user.email "demo@example.invalid"
```

</details>

## From chat to code review

| Check API changes and test results in chat | Pick the lines to commit in Git |
| --- | --- |
| ![Claude Code adds an hourly option to the usage API](assets/screenshots/en/chat.png) | ![The test file is staged and several lines of the implementation are selected](assets/screenshots/en/changes.png) |

### Keep track of sessions

- **Resume a conversation.** Kuai supports Claude Code, Codex, OpenCode, Antigravity CLI and pi. Install the tools you need on the host and sign in as required. Switch between chat and the [original terminal](assets/screenshots/en/terminals.png) in the same session. Paste screenshots or drop files to send them to the host. In chat, type `/resume` (or `/sessions` in OpenCode) to search by title, directory or branch and preview a session before resuming it.
- **Check project settings.** Open the **Details panel** on the right to check the host, directory, branch and MCP servers. Edit instructions such as `CLAUDE.md` and `AGENTS.md` there. In Claude Code, you can also manage memory, reconnect MCP servers and click the context usage indicator for a breakdown.
- **Work in parallel.** Choose **New worktree** for each session to give it a separate directory and branch, then [watch them side by side](assets/screenshots/en/split.png). Open a Claude Code or OpenCode subtask to send a message or file, or stop just that subtask. When Codex asks questions as it works, you can answer some now and the rest later.
- **Schedule work.** In **Sessions → Scheduled tasks**, run tests every weekday or start a review when new commits reach the remote. Tasks use the host's time zone. Each run can start in a fresh worktree and records the output of each step.

### Review line by line

1. Click **Commit** next to **Changes** in the session sidebar to open **Git → Local changes** for review. You can stage files, hunks or individual lines.
2. To ask for revisions, turn off the side-by-side view, hover over a line number and click **Add note**. Open the notes list at the top, select a session and click **Insert into session**. Review the message with your notes and their locations before sending it.
3. To make an edit yourself, Ctrl-click a repository path in the terminal to jump to that line in [Files](assets/screenshots/en/files.png). To use a local editor, map the remote directory to your computer. Windows needs [WinFsp](https://winfsp.dev/). Linux needs `fuse3` and supports folder mounts only.
4. In **All commits**, select a commit at the top, then switch between **Commit**, **Changes** and **All files** below. [Compare branches](assets/screenshots/en/compare.png) or [clean up commits](assets/screenshots/en/curate.png) before pushing. After an accidental reset, use **Recover commits** to create a branch at the earlier commit.

<details>
<summary>Keyboard shortcuts</summary>

| Default keys | Action |
| --- | --- |
| `Ctrl+P` | [Quick open](assets/screenshots/en/palette.png) for repositories, commands, branches and files |
| `Ctrl+Shift+N` | Start a session |
| <kbd>Ctrl</kbd> + <kbd>&#96;</kbd> | Switch between the current repository's sessions and the previous page |
| `Ctrl+Shift+E` | Open Files |
| `Ctrl+Shift+V` | Toggle Markdown source and preview in Files |
| `Ctrl+1` / `Ctrl+2` | Open Local changes / [All commits](assets/screenshots/en/git-light.png) |
| Space | Stage or unstage the selection in the file list or diff |
| `Ctrl+Enter` | Commit from the message field, file list or diff |

View and change key bindings in **Settings → Shortcuts**. When a terminal has focus, most keys go to the running program.

</details>

## Phone and browser

**Android** connects over SSH to the paired computer and reaches other hosts through it. That computer needs a running SSH server and must stay awake. You can configure a jump host to connect from another network.

On the desktop, open **Settings → Phone → Add phone…**, check the address and click **Generate QR code**. Scan it with Kuai for Android. Compare the confirmation codes and click **Allow** on the computer if they match. Keep the QR code private because it contains a temporary key. On your phone, you can review changes, approve or reject commands, take photos and send files to your assistant.

<p align="center"><img src="assets/screenshots/en/phone.png" width="680" alt="Android session list, chat and a command awaiting approval"></p>

**Web access** is off by default. In the host's management page, open **Web**, enable web access and click **Open in browser**. The web server in `kuaid` listens only on the host's loopback address. Kuai forwards the port over SSH for remote hosts.

<details>
<summary>Connect from a computer without Kuai installed</summary>

Run `kuai web enable` on a host with `kuaid` installed and note the port it reports. This example uses the default port, `5824`. Replace `user@host` with your SSH destination. Run the command on your computer and leave it connected.

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

Open `http://127.0.0.1:5824` in a browser. Sign in with your account password on the host or run `kuai web login` there for a one-time code. Press `Ctrl+C` to stop forwarding. To turn off web access, run `kuai web disable` on the host.

</details>

## Command line

The `kuai` CLI works with the same sessions as the desktop app. List sessions first. Replace `t3` with a session ID and `dev` with a host you've added.

```sh
kuai session list
kuai session capture t3 -n 20
kuai --host dev repo status --json
```

The second command returns the last 20 messages in a chat or the last 20 lines on a terminal screen. The third reports branches and changes for repositories on the host. Run `kuai help session capture` for options or see the [CLI reference](crates/kuaid/skill/SKILL.en.md) for more examples.

## Permissions and sync

- **AI permissions.** If neither you nor the preset specifies a mode for a new chat, Claude Code prefers **Full access** (**Automatic** as root) and Codex uses **Automatic**. Check the mode description before sending the first message.
- **Host access.** Terminal programs and plugins run as the signed-in host user. They may use that user's credentials or control other sessions through `kuai`. Worktrees separate code directories only. With ssh-agent forwarding enabled, programs on the host can authenticate with your local keys while connected.
- **Host sync.** By default, Kuai syncs the host entries, passwords and imported private keys you save in **Remote**. Plugins, presets, notification channels and Git hosting settings also sync and can include tokens. Turn off sync by category or host under **Sync** in host management. Previously synced data stays in place. Repositories, workspaces and scheduled tasks stay on their respective hosts.
- **Restart and shutdown.** Restarting `kuaid` from **Daemon** preserves sessions. Shutting it down ends running terminals and puts AI sessions to sleep. On Windows, the system tray icon shows sessions awaiting approval.

## Plugins and development

Kuai includes GitHub and GitLab integrations and previews for Office documents and Jupyter notebooks. Open **Plugins → [Library](assets/screenshots/en/plugins.png)** in host management to add more AI tools, Docker environments and connection types. Enable only trusted plugins. See the [official plugins](https://github.com/finmoor/kuai-plugins-official) and the [plugin development guide](plugins/README.md) (in Chinese).

<details>
<summary>Build from source</summary>

The desktop app uses Rust and GPUI. Use stable Rust. On Windows, install MSVC and the Visual Studio “Desktop development with C++” workload. See the [CI workflow](.github/workflows/ci.yml) for Linux dependencies. Run the following commands from the repository root. Development builds use a separate profile by default.

```sh
git submodule update --init
cargo build --release -p kuaid
cargo run --release -p fr-app
```

- To connect from Windows to a Linux host, run `rustup target add x86_64-unknown-linux-musl` and `cargo build-kuaid` before launching the desktop app.
- To embed the web app, follow the web job in [CI](.github/workflows/ci.yml) to set up Node.js 22, `wasm32-unknown-unknown` and the matching `wasm-bindgen-cli`. Run `node web/scripts/all.mjs` before building `kuaid`.
- Run `cargo test --workspace` for tests. Plugin tests also need Node.js 22 and Python 3.
- [Windows packaging](tools/package.ps1) · [Linux packaging](tools/package-linux.sh) · [Android build](.github/workflows/android.yml) · [Release workflow](.github/workflows/release.yml)

</details>

[Windows guide (Chinese)](tools/package-readme.txt) · [Linux guide (Chinese)](tools/package-readme-linux.txt) · [Report an issue](https://github.com/finmoor/kuai/issues) · [Report a security issue privately](https://github.com/finmoor/kuai/security/advisories/new)

## License

Copyright © 2026 Finn. Kuai is licensed under [GPL-3.0-or-later](LICENSE) and the plugin SDK under [MIT](plugins/sdk/LICENSE). UI icons come from [Lucide](https://lucide.dev/) (ISC) and OS logos from [Simple Icons](https://simpleicons.org/) (CC0). Desktop packages include third-party licenses in `THIRD-PARTY-LICENSES.txt`.
