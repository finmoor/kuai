<div align="center">

<img src="crates/fr-app/assets/icon.png" width="72" height="72" alt="">

<h1>Kuai</h1>

<p><strong>Open-source remote development for AI-assisted coding</strong><br>Windows · Linux · Android · Web</p>

<p>
  <a href="https://github.com/finmoor/kuai/releases/latest"><strong>Download Kuai</strong></a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#connections-and-permissions">Connections and permissions</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="README.md">简体中文</a>
</p>

</div>

Open a Git repository over SSH and run Claude Code or Codex there. Your assistant, builds and tests keep running on the host even if the connection drops.

**Review uncommitted changes without a local clone.** Leave notes on individual lines, send them back to the original session and choose what to commit.

![Claude Code reports test results on a remote host. The sidebar shows sessions in other repositories and a deployment waiting for approval.](assets/screenshots/en/session-dark.png)

## Send review notes back to your assistant

In this demo, the Mochi team wants an hourly view of its usage chart. One session is updating the API in `mochi-api`. Another is adding the switch in `mochi-web`.

Both API tests pass, yet the query skips hours with no events. If usage is 3 at 10:00 and 5 at noon, with no events at 11:00, the query returns `[3, 5]`. The chart needs `[3, 0, 5]`.

In **Git → Local changes**, turn off the side-by-side view, find `GROUP BY start` and click **Add note** beside the line number.

<p align="center">
  <img src="assets/screenshots/en/review-dark.png" width="93%" alt="An inline note on GROUP BY start in usage.ts asks for a zero at 11:00 and a regression test. The test file is staged.">
</p>

Open the notes list, choose the API session and click **Insert into session**. Kuai collects your notes, file paths, line numbers and the relevant code into one message for you to review and send.

Check that the new test covers `[3, 0, 5]`. Select lines and press Space to stage them, or stage whole hunks or files. You can compare branches, tidy up commits and resolve conflicts in both local and remote repositories.

<details>
<summary><strong>Edit remote files directly</strong></summary>

Ctrl-click a repository path in the terminal to open **Files** at that line. Press `Ctrl+S` to save directly to the host. If another program has changed the file, Kuai warns you before saving.

![The remote file tree and the editor with the cursor on the default value of the usage parameter](assets/screenshots/en/editor-dark.png)

To use your usual editor, mount a remote directory as a local folder. Windows requires [WinFsp](https://winfsp.dev/) and also supports drive letters. Linux requires `fuse3`.

</details>

## Approve commands from your phone

At the top of the session list, **Roll out api 1.2.1** is waiting for approval. Open the Android notification to see the full command in that same session, then approve or reject it. You can also review changes, answer questions and send screenshots from your phone.

<p align="center">
  <img src="assets/screenshots/en/phone.png" width="610" alt="The Android session list, the usage API conversation and the command awaiting approval">
</p>

On the desktop, generate a QR code in **Settings → Phone → Add phone…**. Scan it with Kuai for Android and compare the confirmation codes before allowing the connection. Your phone connects to the paired computer over SSH and reaches other hosts through it. That computer needs a running SSH server and must stay awake.

## Quick start

The desktop app requires **Git 2.31 or later**. Choose a package on the [releases page](https://github.com/finmoor/kuai/releases/latest).

| Platform | Package |
| --- | --- |
| [Windows 10 / 11 x64](tools/package-readme.txt) | Run the installer (`*-setup.exe`) for the current user, or extract the full `.zip` and run `Kuai\kuai.exe`. |
| [Linux x86_64](tools/package-readme-linux.txt) | Use the `.deb` on Ubuntu or Debian, or choose the `.AppImage` or `.tar.gz`. Requires glibc 2.35 or later, Vulkan and X11 or Wayland. |
| Android 8.0 or later, ARM64 | Install the `.apk` and [pair your phone](#approve-commands-from-your-phone). |

1. **Open a repository.** Choose **Add local repository…** for a local project. For a remote project, [check what syncs](#connections-and-permissions) first. Open the host menu in the upper left, choose **Add host…** and enter an SSH address or an alias from `~/.ssh/config`. Verify the host key fingerprint, connect and choose **Open repository…**.
2. **Choose an assistant.** On the host that holds the repository, open **AI programs** to install Claude Code, Codex, OpenCode, Antigravity CLI or pi. Use your own account and subscription. Skip this step if you only need Git, a terminal or the editor.
3. **Start a session.** Press `Ctrl+Shift+N`, choose a repository and a program, and try **Ask every time** for your first chat. Type your request and press Enter. Press `Ctrl+1` to see what changed.

Switch between **Chat** and **Terminal** in the same session. The **Details panel** on the right shows the current directory, branch and MCP servers. You can also edit project instructions such as `CLAUDE.md` and `AGENTS.md` there.

## Start a code review from the terminal

With Codex installed and signed in, run this command in a repository. The new session appears in the desktop app, where you can follow up.

```sh
kuai session new --chat codex --mode supervised "Review the last commit and suggest one test to add. Leave the files unchanged."
```

For a second opinion, choose **Hand off** in the Codex session and select Claude Code. It reads the transcript in a new session while the original stays open. To make changes in parallel, choose **New worktree** for each session to give it a separate directory and branch.

In **Sessions → Scheduled tasks**, schedule a review of the previous day's commits every weekday, or trigger a review when new commits reach the remote. Tasks use the host's time zone. [More CLI examples](crates/kuaid/skill/SKILL.en.md)

## Connections and permissions

Kuai uses your system's OpenSSH client to connect to x86_64 Linux and Windows hosts. The host needs an SSH server and Git 2.31 or later. On the first connection, Kuai installs its daemon, `kuaid`, under `~/.kuai/` for the signed-in user. No root access, additional public port or Kuai account is required.

The daemon manages your terminals. As long as the host stays awake and `kuaid` keeps running, you can quit the desktop app and reconnect to the same sessions. For an SSH shell, file transfers or port forwarding alone, use **Remote**. The destination needs no `kuaid` installation.

- **Add only trusted hosts.** By default, Kuai syncs the host entries, passwords and imported private keys saved in **Remote**. Plugins, presets, notification channels and Git hosting settings also sync and can include tokens. Disable sync by category or host under **Sync** in host management. Existing copies stay in place.
- **Check permissions before sending.** If neither you nor the preset specifies a mode, Claude Code defaults to **Full access** (**Automatic** as root) and Codex to **Automatic**. Terminal programs and plugins run as the signed-in user and may access that user's credentials and other sessions.

<details>
<summary><strong>Connect from a browser</strong></summary>

Web access is off by default. In host management, open **Web**, enable access and select **Open in browser**. The web server in `kuaid` listens only on the host's loopback address. Kuai forwards the port automatically for remote hosts.

To use a computer without Kuai installed, first run `kuai web enable` on the host. This example uses the default port, `5824`. Replace `user@host` with your SSH destination and run the following command on the computer.

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

Keep the tunnel open and visit `http://127.0.0.1:5824`. Use your account password on the host or run `kuai web login` there for a one-time code.

</details>

## Development and plugins

Install [official plugins](https://github.com/finmoor/kuai-plugins-official) for Docker, VNC and other tools from **Plugins → Library** in host management. You can also [write plugins](plugins/README.md) in any language to add coding assistants, file previews, notification channels or steps for scheduled tasks.

<details>
<summary><strong>Build the desktop app from source</strong></summary>

The desktop app uses Rust and GPUI. Install stable Rust. On Windows, use MSVC with the Visual Studio “Desktop development with C++” workload. For Linux dependencies, see [CI](.github/workflows/ci.yml).

```sh
git submodule update --init
cargo build --release -p kuaid
cargo run --release -p fr-app
```

To connect from Windows to a Linux host, run `rustup target add x86_64-unknown-linux-musl` and `cargo build-kuaid` before launching the app. To embed the web client, follow the web job in CI and run `node web/scripts/all.mjs` before building `kuaid`.

Development builds use a separate profile by default. Running `cargo test --workspace` requires Node.js 22 and Python 3. See also [desktop packaging](.github/workflows/release.yml) and the [Android build](.github/workflows/android.yml).

</details>

---

[Report a bug or suggest a feature](https://github.com/finmoor/kuai/issues) · [Report security issues privately](https://github.com/finmoor/kuai/security/advisories/new)

Copyright © 2026 Finn · [GPL-3.0-or-later](LICENSE) · [Plugin SDK (MIT)](plugins/sdk/LICENSE) · [Lucide (ISC)](https://lucide.dev/) · [Simple Icons (CC0)](https://simpleicons.org/)
