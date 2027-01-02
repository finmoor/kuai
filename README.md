<div align="center">

<img src="crates/fr-app/assets/icon.png" width="72" height="72" alt="">

<h1>Kuai</h1>

<p><strong>Open-source remote development for AI-assisted coding</strong><br>Windows · Linux · Android · Web</p>

<p>
  <a href="https://github.com/finmoor/kuai/releases/latest"><strong>Download Kuai</strong></a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#connections-and-permissions">Connections and permissions</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="README.zh-CN.md">简体中文</a>
</p>

</div>

Open a Git repository over SSH and run Claude Code or Codex there. Your assistant, builds and tests keep running on the host even if the connection drops.

**Review uncommitted changes without a local clone.** Leave notes on individual lines, send them back to the original session and choose what to commit.

![Claude Code reports test results on a remote host. The sidebar shows sessions in other repositories and a deployment waiting for approval.](assets/screenshots/en/session-dark.png)

## Send review notes back to your assistant

In this demo, the Mochi team wants an hourly view of its usage chart. One session is updating the API in `mochi-api`. Another is adding the switch in `mochi-web`.

Both API tests pass, but the query skips hours with no events. Suppose usage is 3 at 10:00 and 5 at noon, with no events at 11:00. Reading the `units` values from `buckets` in time order gives `[3, 5]`. The chart needs `[3, 0, 5]`.

Stay on `dev-server` and open `usage.ts` in **Git → Local changes**. If **Side by side** is on, turn it off. Hover over `GROUP BY start` on line 40 and click **Add note** beside the line number.

<p align="center">
  <img src="assets/screenshots/en/review-dark.png" alt="In usage.ts on dev-server, a note under GROUP BY start on line 40 asks for a zero at 11:00 and a regression test.">
</p>

Click **1 note** in the Git toolbar, choose the API session and click **Insert into session**. Kuai collects your notes, file paths, line numbers and the relevant code into one message for you to review and send.

After the assistant updates the code, check that the new test covers `[3, 0, 5]`. Select lines and press Space to stage them, or stage whole hunks or files. You can compare branches, tidy up commits and resolve conflicts in both local and remote repositories.

<details>
<summary><strong>Edit remote files directly</strong></summary>

Ctrl-click a repository path in the terminal to open **Files** at that line. Press `Ctrl+S` to save directly to the host. If another program has changed the file, Kuai warns you before saving.

![The remote editor shows day as the default value for granularity in usage.ts.](assets/screenshots/en/editor-dark.png)

To use your usual editor, mount a remote directory as a local folder. Windows requires [WinFsp](https://winfsp.dev/) and also supports drive letters. Linux requires `fuse3`.

</details>

## Approve commands from your phone

At the top of the session list, **Roll out api 1.2.1** is waiting for approval. Open the Android notification to see the full command. Check the deployment name (`mochi-api`) and image tag (`1.2.1`) before you approve or reject it.

<p align="center">
  <img src="assets/screenshots/en/approval-dark.png" width="356" alt="The Android approval card shows the full kubectl command above the Reject and Approve buttons.">
</p>

Switch back to `mochi-api` on your phone to [read the full reply and see which files changed](assets/screenshots/en/usage-light.png), ask a follow-up question or send a screenshot.

To pair your phone, open **Settings → Phone → Add phone…** on the desktop. Scan the QR code with Kuai for Android and make sure the confirmation codes match before pairing. The QR code contains a temporary key, so keep it private.

Your phone connects over SSH to the paired computer and reaches other hosts through it. That computer needs a running SSH server and must stay awake. If your phone can't connect directly, change the address or configure a jump host in **Settings → Phone**.

## Quick start

Choose a package on the [releases page](https://github.com/finmoor/kuai/releases/latest). Run `git --version` in a terminal to check that **Git 2.31 or later** is on your `PATH`. For remote connections, run `ssh -V` to check for a local OpenSSH client.

| Platform | Package |
| --- | --- |
| [Windows 10 / 11 x64](tools/package-readme.en.txt) | Run the installer (`*-setup.exe`) for the current user, or extract the full `.zip` and run `Kuai\kuai.exe`. |
| [Linux x86_64](tools/package-readme-linux.en.txt) | Requires glibc 2.35 or later, Vulkan and X11 or Wayland. On Ubuntu or Debian, install the `.deb` with your package manager. You can also make the `.AppImage` executable and run it, or extract the full `.tar.gz` and run `./Kuai/kuai`. |
| Android 8.0 or later, ARM64 | Install the `.apk` and [pair your phone](#approve-commands-from-your-phone). |

Kuai follows your system language by default, or your browser language on the web. To override it, open **Settings → General → Language** on desktop or the web. On Android 13 or later, use the system's app language settings.

> **Check what syncs before you connect.** Kuai shares one host list across your hosts and syncs the host entries, passwords and imported private keys saved in **Remote** by default. Plugins, presets, notification channels and Git hosting settings also sync and may include tokens. Add only hosts you trust.
>
> To keep **Remote** entries on this computer, start the desktop app and run `kuai sync off ssh` in a local terminal before adding a host. This disables only that category across all hosts. Run `kuai help sync off` for the other categories.

1. **Open a repository.** Choose **Add local repository…** for a local project. For a remote project, open the host menu in the upper left, choose **Add host…** and enter an SSH address or an alias from `~/.ssh/config`. Verify the host key fingerprint, connect and choose **Open repository…**.
2. **Add your other computers.** On a new computer, choose **Join existing hosts** and enter a join code from **Add host…** on one you already use. Your hosts, plugins, presets and settings follow. Hosts you add yourself can't connect to the others until you turn on **Can connect to other hosts**.
3. **Install an assistant and sign in.** Open the host menu in the upper left. Choose **Manage this computer…** or the entry for your remote host, such as **Manage dev-server…**. In **AI programs**, install Claude Code, Codex, OpenCode, Antigravity CLI or pi. Choose **Sign in…** if needed. Each program uses your own account and quota. Skip this step if you only need Git, a terminal or the editor.
4. **Start a session.** Press `Ctrl+Shift+N` and choose a repository and a program. For your first chat, choose **Ask every time** if the program offers it. Type your request and press Enter. Press `Ctrl+1` to see what changed.

Switch between **Chat** and **Terminal** in the same session. The **Details panel** on the right shows the current directory, branch and MCP servers. You can also edit project instructions such as `CLAUDE.md` and `AGENTS.md` there.

## Start a code review from the terminal

Once you've signed in to Codex, run this command in the repository directory on the host where the code lives. The new session also appears in the desktop app, where you can ask follow-up questions.

```sh
kuai session new --chat codex --mode supervised "Review the last commit and suggest one test to add. Leave the files unchanged."
```

If your shell can't find `kuai`, use `~/.kuai/bin/kuai` on Linux or `%USERPROFILE%\.kuai\bin\kuai.exe` on Windows.

For a second opinion, choose **Hand off** in the Codex session and select Claude Code. It reads the transcript in a new session while the original stays open. To make changes in parallel, choose **New worktree** for each session to give it a separate directory and branch.

In **Sessions → Scheduled tasks**, schedule a review of the previous day's commits every weekday, or trigger a review when new commits reach the remote. New tasks use your time zone; you can switch a task to the host's. [More CLI examples](crates/kuaid/skill/SKILL.en.md)

## Connections and permissions

Kuai uses your system's OpenSSH client to connect to x86_64 Linux and Windows hosts. The host needs an SSH server and Git 2.31 or later. When you first connect, Kuai installs its daemon, `kuaid`, under `~/.kuai/` for the signed-in user. No root access, additional public port or Kuai account is required.

`kuaid` manages your terminals. As long as the host stays awake and the daemon keeps running, you can quit the desktop app and reconnect to the same sessions. For an SSH shell, file transfers or port forwarding alone, use **Remote**. The destination needs no `kuaid` installation.

- **Choose what syncs.** [Before the first connection](#quick-start), you can turn off individual categories from the command line. Once connected, open **Sync** in host management to disable sync by category or host. Existing copies stay in place.
- **Check permissions before sending.** If neither you nor the preset specifies a mode, Claude Code defaults to **Full access** (**Automatic** as root) and Codex to **Automatic**. Terminal programs and plugins run as the signed-in user and may access that user's credentials and other sessions.

<details>
<summary><strong>Connect from a browser</strong></summary>

Web access is off by default. In host management, open **Web**, enable access and select **Open in browser**. Enabling web access keeps `kuaid` running and tries to enable automatic startup at boot.

The web server listens only on the host's loopback address. For remote hosts, Kuai forwards the port over SSH by default. If you configure an external address, Kuai opens that address directly.

To use a computer without Kuai installed, first run `kuai web enable` on the host. This example uses the default port, `5824`. Replace `user@host` with your SSH destination and run the following command on the computer.

```sh
ssh -N -L 127.0.0.1:5824:127.0.0.1:5824 user@host
```

Keep the tunnel open and visit `http://127.0.0.1:5824`. Use your account password on the host or run `kuai web login` there for a one-time code. To turn off web access, run `kuai web disable` on the host.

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

These commands build `kuaid` only for the current operating system. To connect across platforms, prepare the version for the remote host before launching the desktop app.

- From **Windows to Linux**, run `rustup target add x86_64-unknown-linux-musl` and `cargo build-kuaid`.
- From **Linux to Windows**, place the Windows versions of `kuaid.exe`, `conpty.dll` and `OpenConsole.exe` in `kuaid/x86_64-pc-windows-msvc/` next to the desktop executable. See the [Linux packaging script](tools/package-linux.sh).

To embed the web client, follow the web job in CI and run `node web/scripts/all.mjs` before building `kuaid`.

Development builds use a separate profile by default. To run the tests, install Node.js 22, Python 3 and [cargo-nextest](https://nexte.st). `node tools/check.mjs` tests what you changed; `node tools/check.mjs all` runs everything. See also [desktop packaging](.github/workflows/release.yml) and the [Android build](.github/workflows/android.yml).

</details>

---

[Report a bug or suggest a feature](https://github.com/finmoor/kuai/issues) · [Report security issues privately](https://github.com/finmoor/kuai/security/advisories/new)

Copyright © 2026 Finn · [GPL-3.0-or-later](LICENSE) · [Plugin SDK (MIT)](plugins/sdk/LICENSE) · [Lucide (ISC)](https://lucide.dev/) · [Simple Icons (CC0)](https://simpleicons.org/)
