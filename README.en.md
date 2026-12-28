<div align="center">

<img src="crates/fr-app/assets/icon.png" width="104" height="104" alt="Kuai">

<h1>Kuai</h1>

<h3>Run Claude Code on your server. Develop like it's local.</h3>

<p><b>Close the laptop and it keeps coding. Open it and review every line.</b></p>

<p>
Run Claude Code and Codex on a server and stay in control from one desktop window:<br>
<b>terminals that survive disconnects</b> · <b>line-by-line Git review</b> · <b>an editor for the server's files</b><br>
Builds, tests and several AI assistants at once use the server's CPU and memory; your computer only draws the screen.
</p>

<p><sub>Windows · Linux · Android · browser · connects over SSH · no relay server, no account · no root and no open port on the server · open source</sub></p>

<p>
<a href="https://github.com/finmoor/kuai/releases/latest"><img src="https://img.shields.io/github/v/release/finmoor/kuai?style=flat-square&label=release&color=3b82f6" alt="Latest release"></a>
<a href="https://github.com/finmoor/kuai/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/finmoor/kuai/ci.yml?branch=main&style=flat-square&label=CI" alt="CI"></a>
<img src="assets/badges/windows.svg" alt="Windows 10 | 11">
<img src="assets/badges/linux.svg" alt="Linux x86_64">
<img src="assets/badges/rust-gpui.svg" alt="Rust + GPUI">
<a href="#license"><img src="assets/badges/license.svg" alt="GPL-3.0"></a>
</p>

<p>
<a href="#download"><b>Download</b></a> ·
<a href="#three-jobs-one-window">Features</a> ·
<a href="#phone-and-browser">Phone and browser</a> ·
<a href="#plugins">Plugins</a> ·
<a href="#command-line">Command line</a> ·
<a href="#up-and-running-in-five-minutes">Getting started</a> ·
<a href="#how-it-works">How it works</a> ·
<a href="#security">Security</a> ·
<a href="CHANGELOG.md">Changelog</a> ·
<a href="README.md">简体中文</a>
</p>

<img src="assets/screenshots/en/hero.png" alt="Three pages of the same window: Claude Code running on the Sessions page, the commit graph and diff on the Git page, and the file tree and editor on the Files page">

<sub>Three pages of one window: Sessions, Git and Files, on the remote host dev-server. Projects, people and conversations shown are demo data.</sub>

</div>

## Claude Code is on a server. Now what?

Run Claude Code on your own computer and the laptop runs hot with the fans on; close the lid and the task stops. That is why plenty of people rent a VPS just to run it: it can work for hours, and you can rebuild the machine when it gets messy. The awkward part is working with that server.

| With SSH alone | With Kuai |
|---|---|
| The SSH session drops and the half-finished task goes with it, so you wrap everything in tmux | Terminals live on the server: lose the network, close the window or the laptop, and they keep running. Open Kuai again and the screen is as you left it |
| Several tasks are running and you cannot tell which one is waiting for you | One page lists the terminals of every repository on this host (one host per window) and tells you when one stops |
| It stops and waits for your approval while you are away from the computer | Your phone gets a notification: read the exact command, approve it, or hand out the next task |
| To show it a screenshot you upload the file first, then paste the path | Paste the screenshot or drop the file on the terminal; it is uploaded for you |
| It changed dozens of files and all you have is `git diff` in a terminal | Review side by side, stage the lines you want, discard the rest |
| It rebased or reset a branch into a mess and you dig through the reflog to get it back | Recover commits lists every move of your branches, and you create a branch at any step; a rebase, reset or merge done in Kuai can simply be undone |
| To fix two lines you reach for vim or set up a remote editor | The file tree and editor are right there; Ctrl-click a path in the terminal to land on that line |
| On another computer you set everything up again | Workspaces are stored on the server: connect from another computer and the repositories and terminals are there |

Kuai installs a resident program, `kuaid` (a single file, no root, no open port), on the host and talks to it over SSH: terminals run on the host, git runs on the host, files are read and written on the host, and Kuai on your computer only draws the result. Repositories on this computer work the same way.

> The name is the Chinese word for chopsticks (筷子, *kuàizi*): chopsticks instead of a fork. 筷 also sounds like 快, "fast".

## Three jobs, one window

Sessions, Git and Files sit side by side in the title bar, next to the Remote page, and each window shows one host. Let it run, review what it changed, fix two lines yourself, all without leaving the window.

### ① Run: close the laptop, it keeps working

Sessions run on the host: inside a repository, or without one, in a scratch directory on the host. Close the window, quit Kuai, lose the network or close the laptop: Claude Code inside keeps running. Open Kuai again and you are back where you left, screen contents intact. No tmux needed.

![The Sessions page: sessions of each repository on the left, a conversation with Claude Code on the right](assets/screenshots/en/chat.png)

- **Told when it stops**: the Sessions page gathers the sessions of every repository on this host (one host per window; open another window for another host) and lists the ones that wait for you or have a new reply first, with a system notification when Kuai is in the background
- **Several tasks at once**: a repository can have several terminals; rename them, or view 2 to 4 side by side
- **Hand it a screenshot**: copy a screenshot and paste, or drop images and files on the terminal; they are uploaded to the host
- **Chat or terminal, switch any time**: Claude Code, Codex, OpenCode, Antigravity CLI and pi run as the native programs in a terminal; the same session can be shown as a chat or as the terminal
- **Read it before you approve it**: approval cards spell out the full command, the changes and the working directory; questions, plans and model changes are answered in the chat too
- **Find an earlier conversation**: search every conversation on the host and pick up where it left off
- **Claude Code in one click**: a new terminal can start Claude Code, Codex, OpenCode, Antigravity CLI, pi or a command of your own, or continue the last conversation
- **Work that starts on time**: scheduled tasks open a terminal on the host at the set time and start Claude Code, Codex and others with the model, reasoning effort and prompt you chose, say to review yesterday's commits every morning. The host runs them, so Kuai can stay closed, and each run can get a fresh worktree
- **Find your way in a long conversation**: the input area stays pinned at the bottom while you scroll back; the marks on the left are the messages you sent, with a preview on hover and a jump on click
- Terminals of local repositories also keep running after Kuai quits

<table>
  <tr>
    <td width="50%" valign="top"><img src="assets/screenshots/en/terminals.png" alt="The terminal of the same session"><br><sub><b>Terminal</b> · switch the same session back and it is plain Claude Code</sub></td>
    <td width="50%" valign="top"><img src="assets/screenshots/en/split.png" alt="Two sessions side by side"><br><sub><b>Side by side</b> · several sessions at work, all in view</sub></td>
  </tr>
</table>

### ② Review: every line it changed, in front of you

When Claude Code is done, switch to the Git page: read the changes side by side, stage the lines you want, discard the rest, then commit and push.

![Local changes: a few lines selected for staging, with the commit message below](assets/screenshots/en/changes.png)

- **Stage and discard by file, hunk or line**, and undo a discard; side-by-side view, inline word diff, ignore whitespace, image diff
- **A way back when it gets it wrong**: undo a rebase, reset, merge or pull right from the notification; Recover commits lists every move of HEAD and your branches, including resets and rebases it ran in the terminal, and creates a branch at any step
- **Clean up before you push**: reorder, reword, fold, split or drop the string of small commits it left behind, then push
- **Hooks are no longer a black box**: hook output is shown live while committing; when a hook fails your message is kept, and you can view the output or skip the hook

The Git page is a full graphical Git client, modelled on [Fork](https://fork.dev/):

<table>
  <tr>
    <td width="50%" valign="top"><img src="assets/screenshots/en/curate.png" alt="Clean up commits"><br><sub><b>Clean up commits</b> · reorder, reword, fold, split or drop before pushing</sub></td>
    <td width="50%" valign="top"><img src="assets/screenshots/en/palette.png" alt="Quick open"><br><sub><b>Quick open</b> · Ctrl+P finds repositories, commands, branches and files</sub></td>
  </tr>
  <tr>
    <td width="50%" valign="top"><img src="assets/screenshots/en/compare.png" alt="Comparing two branches"><br><sub><b>Compare</b> · any two branches, tags, commits or the local changes</sub></td>
    <td width="50%" valign="top"><img src="assets/screenshots/en/git-light.png" alt="The Git page in a light theme"><br><sub><b>Commit graph</b> · 13 color themes, one for dark mode and one for light</sub></td>
  </tr>
</table>

- **Commit graph**, with branches, remotes, tags and stashes grouped into folders by name; search commits by message, author, hash, file path or changed content
- **Merge, rebase, cherry-pick, revert, reset**; a merge tells you beforehand whether it will conflict; select several commits to act on them at once, or drag a branch onto the current one to merge it
- **Conflict resolution**: current and incoming side by side on top (with the common ancestor if you like), take a side for each conflict, and edit the result below; or hand the file to an external tool such as Beyond Compare, WinMerge or Meld
- **Compare and history**: compare any two branches, tags, commits or the local changes; file and directory history, blame; restore a file to the version in any commit
- **Patches**: export or copy local changes, commits, stashes or a comparison as a patch; apply a patch from a file, the clipboard or by dropping it in, checked before it is applied
- **Hosting sites**: see the pull requests and checks of branches and commits and create pull requests (GitHub, GitLab); open the repository, a commit or a branch in the browser (also Gitee, Gitea, Bitbucket), no sign-in needed
- **Custom commands**: add your own commands to the context menus of commits, branches and files, for example to have Claude Code review the selected commit
- **Worktrees, sub-repository overview, submodules**; background auto-fetch; the full output of pushes and pulls, including what server hooks say, in the Output panel at the bottom

### ③ Edit: files on the server, as if they were local

![The Files page: the file tree of a remote repository on the left, the editor on the right](assets/screenshots/en/files.png)

- **File tree**: create, rename, delete, upload and download; modified and untracked files are marked, and you can filter by name
- **Editor**: line numbers, syntax highlighting, find and replace; if another program has changed the file, you are asked before saving over it; images are shown inline and Markdown can be previewed
- Reads and writes go through the SSH connection that is already open: **no SFTP to configure**, and it works through jump hosts too
- **Directory mapping**: map a directory on the host to a drive letter or folder on this computer and open it with Explorer, VS Code or any local program (on Windows it needs [WinFsp](https://winfsp.dev/), which Kuai can install for you; on Linux it needs fuse3 and maps to folders only)

### Three pages that work together

- **Terminal → Files**: hold <kbd>Ctrl</kbd> and click a file path in the terminal to open it on the Files page at that line; right-click a path to open a web page in the browser, open the file in its default program or copy the path
- **Files → Git**: see the changes to the file you are editing, and the commits that touched it
- **Git → Files**: right-click a changed file and open it on the Files page
- **Files → Terminal**: open a new terminal in the file's directory
- <kbd>Ctrl</kbd>+<kbd>&#96;</kbd> switches between the current repository's sessions and the page you were on, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> goes to the Files page, and <kbd>Ctrl</kbd>+<kbd>P</kbd> finds repositories, commands, branches and files

The Remote page is for machines without `kuaid`: sign in to any host's terminal over SSH, browse and transfer files, set up port forwards and quick commands. Plugins add Telnet, FTP and VNC connections and list the hosts in your Tailscale network. Hosts, passwords and keys sync across your hosts, and a host that can't be reached directly is reached through another one. Plugins, presets, notification channels, appearance and shortcuts sync the same way, and you can turn off any category or host.

Also: Chinese and English UI, 13 color themes, start at sign-in, several windows for the same host, customizable shortcuts, and one-click updates verified by SHA-256.

## Phone and browser

![The Android app: the session list, a conversation with Claude Code, a command waiting for approval](assets/screenshots/en/phone.png)

**The Android app** connects to your hosts directly over SSH, again without a relay server or an account; scan the QR code under "Settings → Phone" in the desktop app to add it. It notifies you when a session waits for approval or has a new reply, and you can allow a request right from the notification. Chats, terminals, changes, files and scheduled tasks can all be viewed and operated.

On a computer without Kuai, use **a browser** to open the sessions on a host. `kuaid` ships with a web page that is off by default:

```bash
kuai web enable                               # on the host: listens on 127.0.0.1:5824 only
ssh -N -L 5824:127.0.0.1:5824 user@host       # on your computer: forward the port
```

Open `http://localhost:5824` and sign in with the password of your account on the host; for accounts that sign in with keys only, `kuai web login` creates a single-use sign-in code. You can also turn it on in Kuai under "Manage this host › Web" and click "Open in browser" to go straight in. The web page looks and works nearly the same as the desktop app; what a browser cannot do, such as directory mapping and external diff and merge tools, is left out. It works in phone browsers too.

## Plugins

![The plugin library: browse by category, read about a plugin, install it](assets/screenshots/en/plugins.png)

Find and install plugins under "Manage this host › Plugins". They live on the host, so the desktop app, the web page and the phone share them:

- **Connect more**: chats with CodeBuddy Code, terminals with Qwen Code, Kimi Code CLI and GitHub Copilot CLI, Docker containers, Telnet, FTP and VNC, the hosts in your Tailscale network, passwords in KeePassXC and 1Password
- **Extend the UI**: pages in the title bar, panels in the session details, commands in menus and under "/", file previews, notification channels, steps and triggers for scheduled tasks
- **Write your own**: in any language, over standard input and output; any git repository can be added as a plugin source. The docs are in [plugins/README.md](plugins/README.md), and the SDK is MIT licensed

Common features such as GitHub, GitLab, prompts and previews of archives and Jupyter notebooks are built in, with nothing to install. Before you enable a plugin, Kuai lists what it will connect to, run, read and write.

## Command line

The sessions, repositories, workspaces, presets, scheduled tasks, hosts, SSH hosts and files you see in the window can also be listed and changed with the `kuai` command: run on a host, it works on that host; run on your computer with `--host <host>`, it works on that host. Its entry point `~/.kuai/bin/kuai` is on PATH (through `~/.local/bin` on Linux), so just run `kuai` in a terminal; `--current` means the terminal you are in.

```bash
kuai session list                           # sessions on this host: terminals, SSH, chats
kuai --host vps session list                # from your computer: the sessions on host vps
kuai session new --cwd ~/app -- claude      # open a terminal running Claude Code
kuai session send t3 "Run the tests and fix the failing ones" --enter
kuai session capture t3 --tail 20           # the last 20 lines on t3's screen
kuai task run nightly-review --wait         # run a scheduled task now and wait for it
```

- **For AI assistants too**: Claude Code can open terminals of its own to hand out work, and read the screens of other terminals
- **For scripts**: `--json` gives stable fields and `-q` prints only IDs; deleting, stopping and the like list what will be affected and ask first in a terminal, and need `--yes` in a script
- Changes made on the command line show up in Kuai's window right away; help follows the system language, and `kuai completion` generates completions for bash, zsh, fish and PowerShell

## Leave the heavy lifting to the server

Running Claude Code on your own computer takes more than a terminal window: each Claude Code process uses a few hundred MB of memory, and the installs, builds, tests and dev servers it starts each take their share. Put them on a server and drive them from Kuai:

- **The CPU, memory and battery in use are the server's.** Your computer runs one native program, Kuai (written in Rust, not Electron, under 200 MB of memory); a thin or ageing laptop is enough.
- **How many tasks run at once depends on the server, not on your computer.** When that is not enough, resize the server and keep the laptop.
- **The development environment stays off your computer.** Node, dependencies, Docker and databases live on the server and can be rebuilt when they get messy; besides Kuai, your computer only needs git and ssh.
- **All it can touch is that server.** Claude Code has every right of the signed-in user on the server, and its reach ends there: the files on your computer, your SSH private keys and your browser sessions are out of its sight and out of its hands. If you want it to skip permission prompts and just get on with it, a VPS you can rebuild at any time is a safer place for that than your own computer; the limits and the one exception are under [Security](#security).
- **Light on the server too.** `kuaid` is a single program that stays resident in a few dozen MB of memory and needs no runtime such as Node, so a small VPS keeps its resources for Claude Code.

## Up and running in five minutes

1. [Download](#download) and open Kuai.
2. Click the host button in the top-left corner, choose "Add host…" and enter the address, port, user name and password of your VPS (or pick a host alias from `~/.ssh/config`; switch to "Key" for key sign-in). Click "Connect". If it cannot connect, the reason shows on the right, with "Diagnose…" next to it.
3. On first connection Kuai shows the host key fingerprint for you to verify (the dialog explains how); after you confirm, it installs `kuaid` under `~/.kuai` on the host and starts it: **no root, no port open to the network**, and the host does not need Internet access.
4. Once connected, click "Open". The page lists the repositories found under your home directory; click "Open" on one. You can also use "Open repository…" to pick a directory yourself, or "Clone…" and "New project…".
5. On the Sessions page click "New session", choose the repository and Claude Code (model and reasoning effort are optional), write your first message and press Enter. A folder that is not a repository works too: click "Other folder…" when choosing the repository. If Claude Code is not installed on the host yet, the terminal shows the install command at the top and "Run" installs it (Claude Code uses the official installer and needs no Node.js; Codex and OpenCode install through npm); then sign in as prompted.
6. When it is done, press <kbd>Ctrl</kbd>+<kbd>&#96;</kbd> to go to the repository's Git page (or click Git in the title bar), review the changes, stage by line, commit and push.

For a repository on this computer: choose "Manage this computer…" from the host menu and click "Add local repository…", or run `kuai <path>` from a command line.

<details>
<summary><b>Before you start, and common situations</b></summary>

| Where | What you need | How to check or install |
|---|---|---|
| This computer (Windows) | git 2.31 or newer; the OpenSSH client (built into Windows 10 and 11) | `git --version`, `ssh -V`; without git, install [Git for Windows](https://git-scm.com/download/win) |
| This computer (Linux) | git 2.31 or newer, ssh | `sudo apt install git openssh-client` |
| Remote host | Linux x86_64 (ARM is not supported yet) or Windows with the OpenSSH server enabled; SSH sign-in works (a key, or the IP, user name and password from your VPS console) | Try `ssh user@address` from a command line first |
| Remote host | git 2.31 or newer | `git --version`. The git that ships with Ubuntu 20.04 and Debian 11 is too old: on Ubuntu run `sudo add-apt-repository -y ppa:git-core/ppa && sudo apt update && sudo apt install -y git`; on Debian 11 run `sudo apt install -t bullseye-backports git` (enable backports first) |
| Remote host | The AI assistants you want to use, installed and signed in | Claude Code: `curl -fsSL https://claude.ai/install.sh \| bash` (on a Windows host run `irm https://claude.ai/install.ps1 \| iex` in PowerShell), then open a new terminal, run `claude` and follow the prompts to sign in; if `claude` is not found, add `~/.local/bin` to PATH as the installer describes. Codex: `npm install -g @openai/codex`. OpenCode: `npm install -g opencode-ai` |

- **A host** can be a Linux (x86_64) VPS, cloud server or dev box, or a Windows computer with the OpenSSH server enabled; multi-level **jump hosts** are supported, and nothing is installed on the jump host.
- **Connections** use the system OpenSSH client, along with your `~/.ssh/config`, keys and ssh-agent; passwords and key passphrases are kept in Windows Credential Manager, and on Linux in a file under `~/.kuai` that only you can read.
- **Workspaces** are labels on repositories, used to filter the ones you use together. They are stored on the host that holds the repositories: connect from another computer and you see the same list.
- **Updates**: a newer Kuai updates `kuaid` on the host when it connects, without interrupting running terminals.
- **Coming from tmux**: reattach existing tmux sessions on the host with `tmux attach` in a Kuai terminal as usual. Start new tasks directly in Kuai's terminal without another tmux layer: Kuai's terminals already live on the host, and a program inside tmux looks like just tmux to Kuai, so stop alerts and message marks on the Sessions page are not accurate for it.

</details>

## Download

Get it from [GitHub Releases](https://github.com/finmoor/kuai/releases/latest):

| System | File | Notes |
|---|---|---|
| Windows | `kuai-<version>-windows-x64-setup.exe` (recommended) | Installer; installs into your user profile, no administrator rights needed |
| Windows | `kuai-<version>-windows-x64.zip` | Portable; unzip and run `kuai.exe` |
| Ubuntu, Debian | `kuai_<version>_amd64.deb` | `sudo apt install ./kuai_<version>_amd64.deb` |
| Other Linux | `kuai-<version>-linux-x64.AppImage` | Make it executable and run it |
| Linux | `kuai-<version>-linux-x64.tar.gz` | Portable; extract and run `kuai` in it |
| Android | `kuai-android-<version>.apk` | Install it, then scan the QR code in Settings → Phone on the desktop app |

The binaries are not code-signed: on first run Windows may show "Windows protected your PC"; choose "More info", then "Run anyway". You can check each download against the SHA-256 shown next to it on the Releases page. When a new version is out, a notice appears in the title bar and one click updates Kuai; `kuaid` on your hosts needs no separate update. To get new features earlier, switch the update channel to Preview in Settings → About.

<details>
<summary><b>Requirements and installation details</b></summary>

| Where | What |
|---|---|
| This computer (Windows) | 64-bit Windows 10 or 11; git 2.31 or newer on PATH; the OpenSSH client that ships with Windows |
| This computer (Linux) | x86_64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later), an X11 or Wayland desktop, a Vulkan-capable graphics driver (Mesa is fine); git 2.31 or newer and ssh on PATH; saving passwords needs Secret Service (GNOME Keyring, KWallet and so on) |
| Remote host | Linux (x86_64; ARM is not supported yet), or Windows with the OpenSSH server enabled; git 2.31 or newer; no root needed |
| Directory mapping | On Windows, [WinFsp](https://winfsp.dev/) (Kuai offers to install it through winget if it is missing); on Linux, fuse3, folders only |

- The Windows installer puts Kuai in `%LOCALAPPDATA%\Programs\Kuai`; it starts from the Start menu and uninstalls from Settings → Apps. The portable Kuai folder can live anywhere.
- On Linux the .deb installs into `/opt/kuai` and starts from the application menu or as `/opt/kuai/kuai` (`kuai` is the command line); the AppImage and the portable build add Kuai to the application menu on first run.
- Updating: the installer build runs the new installer in the background and the portable build replaces its files; on Linux the .deb is installed by apt after the system asks for administrator authentication, and the AppImage replaces its own file. You can also check from Settings → About. Release notes are in [CHANGELOG.md](CHANGELOG.md) (in Chinese).

</details>

## How it works

```mermaid
flowchart LR
    subgraph pc["Your computer · Windows or Linux"]
        app["Kuai<br/>GPUI client"]
        cli["kuai command"]
        lk["kuaid<br/>connects to the hosts"]
    end
    subgraph host["Remote host · Linux or Windows"]
        kd["kuaid<br/>resident, no root"]
        git["git"]
        term["terminal sessions"]
        files["files"]
    end
    app --> lk
    cli --> lk
    lk ==>|"stdin / stdout of SSH<br/>one per host, no open port"| kd
    kd --> git
    kd --> term
    kd --> files
```

- **git runs on the host.** The client only receives the output and draws it; the code that parses it and lays out the commit graph (`fr-core`) is shared by the client and `kuaid`.
- **`kuaid` is a single statically linked binary** (about 35 MB on Linux, web page included), uploaded over SSH into `~/.kuai`. It exits by itself 10 minutes after the last client has disconnected and the last terminal has ended, unless scheduled tasks are enabled or, on Windows, its notification area icon is shown. It can be set to start at boot under the host button in the title bar → "Manage …" → "Daemon" (on Linux through the user's crontab, no root needed).
- **All traffic goes through the stdin and stdout of SSH**, using the keys and configuration you already have: no port to open in a firewall, no extra account.
- **One interface for the window and the command line.** Kuai and the `kuai` command both reach the `kuaid` on your computer through a local channel (a Unix socket on Linux, a named pipe on Windows), and it reaches the `kuaid` on each host over SSH, with one connection per host that everything shares. Whatever the window can do, the command line can too, on your computer or on the host.
- **A native UI.** The client is written in Rust with [GPUI](https://www.gpui.rs/) (via [gpui-kit](https://github.com/longbridge/gpui-kit)) and drawn on the GPU. In the feasibility test, on a repository with 200,000 commits and up to 13 parallel lanes, parsing the history took 79 ms, laying out the lanes 14 ms, and a frame while scrolling 2.7 ms on average.

## Security

Kuai does not implement its own connection or authentication; it leaves both to SSH. The approach is close to VS Code's Remote - SSH: sign in over SSH and install a server program in the user's home directory.

- **The connection is SSH.** Kuai runs the system OpenSSH client (the one that ships with Windows, or ssh on Linux), which does the authentication and encryption with your `~/.ssh/config`, keys and ssh-agent. Everything between Kuai and `kuaid` travels through the stdin and stdout of that SSH connection.
- **No relay server, no account.** Data moves only between your computer and your host, never through a third-party server. Kuai collects no usage data; apart from the SSH connections and git's own operations, it only contacts GitHub, to check for and download updates (you can turn the check off in Settings) and to read the list of official plugins.
- **No root and no port open to the network on the host.** `kuaid` lives in the user's home directory and runs as the signed-in user, with no more rights than that user already has over SSH. On Linux hosts it listens on no port at all, only on a Unix socket in `~/.kuai/run`; the directory and the socket are accessible to that user alone, and it checks that whoever connects is that user. On Windows hosts it accepts connections only from that user's account through a named pipe; it listens on no port and refuses connections from the network.
- **The web page is off by default.** When turned on, `kuaid` listens on 127.0.0.1 only and accepts nothing from the network; reaching it from another computer takes SSH port forwarding or an HTTPS reverse proxy you set up. You sign in with the password of your account on the host, which the system checks and Kuai never stores; five wrong attempts in a row mean a five-minute wait. The web page cannot reach passwords and private keys stored on the host, nor upgrade or shut down `kuaid`.
- **Programs on the host cannot reach your computer.** In Kuai's protocol only your computer sends requests to the host (the host side only ever asks you to type a password when one is needed), so programs on the host, Claude Code included, cannot read or write files on your computer; files on the host arrive on your computer only when you open, download or map them. Clipboard read requests from the terminal (OSC 52) go unanswered: a program can write to the clipboard but cannot read what is in it. URLs and paths printed in a terminal open only when you click them, and Kuai asks before forwarding a `localhost` port from the host. The exception is ssh-agent forwarding: when it is on (the option in the host's settings, or `ForwardAgent yes` in `~/.ssh/config`), programs on the host can use your keys to sign in to other machines for as long as you are connected, so leave it off unless you need it.
- **Host keys.** The first time you connect to a host, Kuai shows its key fingerprint and records it in `known_hosts` only after you confirm; if the key later changes, Kuai refuses to connect. To look up a fingerprint, run `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on the host (the file name depends on the key type).
- **Passwords and key passphrases** are kept in Windows Credential Manager, and on Linux in a file under `~/.kuai` that only you can read, not in the settings file, and never appear on a command line or in logs. ssh-agent forwarding is off by default and can be enabled per host.
- **Updates.** New versions are downloaded from GitHub Releases and checked against their SHA-256 before installing; a file that does not match is not installed. `kuaid` ships inside the client and is uploaded over SSH, so the host downloads nothing. The installers are not code-signed yet.
- **Open source.** The client and `kuaid` are both in this repository, to read and to build yourself.

Keep in mind: Kuai does not restrict what programs in a terminal do on the host. Claude Code and the like have all the rights of the signed-in user there, exactly as when you run them over plain SSH, and can use `kuai` to work with the other sessions on that host (typing into another terminal, for example); keys and tokens stored on the host (git credentials, API keys and so on) are theirs to use as well, so keep only what the project needs on the host.

Found a security issue? Please report it privately through [Report a vulnerability](https://github.com/finmoor/kuai/security/advisories/new) on the Security tab rather than in a public issue.

## How it compares

- **With [Fork](https://fork.dev/)**: Kuai's Git UI follows Fork closely, and aims to replace it for everyday use. It adds repositories on remote hosts, built-in terminals that outlive the app, the Files page and directory mapping, a Chinese UI, and it is open source. Still missing: bisect, a dedicated Git LFS UI, git-flow, and reviewing or merging GitHub and GitLab pull requests in Kuai (you can view and create them; comments and merges happen on the web page).
- **With an IDE**: Kuai is not an IDE. The Files page is for reading and small edits: there is no code completion, go-to-definition or debugger. For heavier editing, map the directory on the host to this computer and open it in VS Code or another editor. The editor then reads and writes files carried over SSH, which suits editing; git, running and building are still best done on the host. If you need VS Code extensions or a debugger running on the host, use VS Code's Remote - SSH.

## Feedback

Found a bug or have a suggestion? Please open an [issue](https://github.com/finmoor/kuai/issues).

## Keyboard shortcuts

The ones you will use most: <kbd>Ctrl</kbd>+<kbd>P</kbd> quick open (repositories, commands, branches and files), <kbd>Ctrl</kbd>+<kbd>&#96;</kbd> switch between the current repository's sessions and the previous page, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd> the Sessions page, <kbd>Ctrl</kbd>+<kbd>Enter</kbd> commit, and Space on a changed line to stage it.

You can change shortcuts in Settings → Shortcuts, and give each new-terminal preset its own shortcut; the table below lists the defaults.

<details>
<summary><b>All shortcuts</b></summary>

| Key | Action |
|---|---|
| F5 | Refresh the current repository's status and history |
| Ctrl+Enter | Commit (while focus is in the commit message, the file list or the diff) |
| Ctrl+1, Ctrl+2 | Switch to Local changes / All commits on the Git page and move keyboard focus there |
| Ctrl+0 | Go back to HEAD in the commit list |
| Ctrl+Shift+F, Ctrl+Shift+L, Ctrl+Shift+P | Fetch, pull, push (same as the buttons in the top bar) |
| Ctrl+Shift+S | Stash changes |
| Ctrl+F | Find in the current page: search commits on the Git page (or within the diff you are viewing), find in the open file on the Files page, find text in the merge editor |
| Ctrl+P | Quick open: find repositories, commands, branches and tags, files (Up/Down to select, Enter to open or run; start with `>`, `@` or `/` to see only commands, branches or files; Tab on a branch or file lists more actions) |
| Ctrl+, | Open or close Settings |
| Ctrl+W | Close Settings or a management page; on the Files page, closes the open file |
| Ctrl+Tab, Ctrl+Shift+Tab | On the Git and Files pages, next / previous repository of the current workspace |
| Ctrl+` | Show the current repository's sessions on the Sessions page; press again to return to the previous page |
| Ctrl+Shift+` | Start a new session in the current repository |
| Ctrl+Shift+B | Collapse or expand the sidebar (shared by the Sessions, Git and Files pages; hidden when collapsed) |
| Ctrl+Shift+E | Switch to the repository's Files page |
| Ctrl+Shift+A | Open the Sessions page (sessions on this host) |
| Ctrl+Shift+H | Open the Remote page |
| Ctrl+Shift+N | New session: pick a repository (or a folder, or none) and a program, write the first message |
| Ctrl+Shift+↑, Ctrl+Shift+↓ | While typing into a terminal on the Sessions page, switch to the previous / next terminal in the sidebar (the terminal's border turns the accent color while it has the input) |
| F6, Shift+F6 | Move focus between the sidebar and the terminal on the Sessions page |
| F2 | Rename the selected terminal while the sidebar of the Sessions page has focus |
| Ctrl+Alt+←, Ctrl+Alt+→ | Move to the pane on the left / right when viewing terminals side by side |
| Ctrl+mouse wheel | Change the code font size over a diff or the merge editor |
| Alt+←, Alt+→ | Go back / forward (same as the two buttons at the far left of the title bar; the mouse side buttons work too); inside a sub-repository or a worktree, Back first returns to the root repository's overview. Not while focus is in a terminal or a text field |
| Ctrl+S | Save the open file on the Files page |
| Ctrl+Shift+V | Switch a Markdown file on the Files page between preview and source |

Keys in lists (click the list first, or move focus there with Ctrl+1 / Ctrl+2):

| Where | Keys |
|---|---|
| File list in Local changes | Up/Down to move, Shift+Up/Down to extend the selection, Ctrl+A to select the whole column; Space or Enter to stage or unstage; Delete to discard (asks first); Right to enter the diff; Ctrl+Z undoes the last discard. Ctrl-click and Shift-click also multi-select |
| Diff | Up/Down to move between changed lines, Shift+Up/Down to extend the selection; Space or Enter to stage or unstage the selected lines; Delete to discard them (asks first); Left to return to the file list. In the side-by-side view you can also drag over the line numbers to select lines |
| Commit list | Up, Down, PageUp, PageDown, Home, End; Ctrl+C copies the selected commit's hash. Ctrl-click or Shift-click to select several commits and cherry-pick, revert, squash or export them as patches; with exactly two selected you can compare them |
| Sidebar | Up/Down to move, Enter acts as a double-click (switch branch); on a folder, Left collapses and Right expands |
| Blame | Up, Down, PageUp, PageDown, Home, End to select a line; Enter jumps to the commit that changed it; Esc closes |
| File tree on the Files page | Up/Down to move, Left/Right to collapse or expand a folder, Enter to open and keep the file, Space to preview; F2 to rename, Delete to delete (asks first) |

While focus is in a terminal, Kuai handles only these shortcuts (the ones marked "Available in the terminal" on the Shortcuts settings page): Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+1, Ctrl+2, Ctrl+Shift+E, Ctrl+\`, Ctrl+Shift+\`, Ctrl+,, Ctrl+Shift+B, Ctrl+Shift+A, Ctrl+Shift+N, and Ctrl+Shift+↑ / Ctrl+Shift+↓ on the Sessions page. Every other key (Tab, Shift+Tab, Esc, F5, Ctrl+W, Ctrl+F, Ctrl+P, Ctrl+S, function keys, Alt combinations and so on) goes to the program in the terminal (see below for Alt+V). In a terminal: Ctrl+C interrupts (copies when text is selected), Ctrl+Shift+C copies (after you drag to select inside a program that uses the mouse, such as opencode, the program does the copying), Ctrl+V and Shift+Insert paste (an image or a file on the clipboard is pasted as its path; in Settings → Terminal you can send Ctrl+V to the program instead and paste with Ctrl+Shift+V); when the clipboard holds an image or a file, Alt+V (the key Claude Code uses on Windows to paste an image) makes Kuai send it, even if there is also text on the clipboard, and goes to the program otherwise; right-click on a URL or a file path opens a menu (open on the Files page, open in the browser, open in the default program, copy the path and so on), and elsewhere copies when text is selected and pastes otherwise; Shift+PageUp, Shift+PageDown, the mouse wheel and the scrollbar on the right show earlier output. While you are scrolled back, the input area stays pinned at the bottom, typing does not move the view, and Enter returns to the bottom; the marks on the left are the messages you sent: hover to preview, click to jump. Ctrl+click a URL or a file path to open it (rest the mouse on one for a moment to see a dashed underline and a hint): URLs open in the browser (a `localhost` address printed in a terminal on a remote host is forwarded to this computer over SSH first, after you confirm), files in the repository open on the Files page at that line, and other files open in their default program (on a remote host, a copy is opened). When the program in the terminal uses the mouse (opencode, or Claude Code in fullscreen mode), clicks, drags, right-clicks and the wheel go to the program; hold Shift to let Kuai handle them instead: drag to select text, right-click for the menu or to copy and paste, scroll through the terminal's history.

</details>

## Development

You need Rust (stable, MSVC toolchain) and the Visual Studio Build Tools ("Desktop development with C++"). The first build takes about 5 minutes.

```bash
# kuaid for Linux hosts (first: rustup target add x86_64-unknown-linux-musl)
cargo build-kuaid

# the client; give it a directory to open it
cargo run --release -p fr-app -- [directory]

# kuaid for Windows hosts and for local terminals
cargo build --release -p kuaid

# the web page, into web/dist; a kuaid built afterwards includes it
# (needs Node.js 22, the wasm32-unknown-unknown target and wasm-bindgen-cli)
node web/scripts/all.mjs

# tests; the official plugins are in a submodule, fetch it first
git submodule update --init
cargo test --workspace

# installer and zip into dist/ (needs Inno Setup 6)
pwsh tools/package.ps1
```

The Linux client is built on Linux after installing the GPUI development packages (the Ubuntu and Debian package names are in `.github/workflows/ci.yml`); `tools/package-linux.sh` makes the tar.gz, the .deb and the AppImage.

| Path | Contents |
|---|---|
| `crates/fr-core` | Runs git, parses its output, lays out the commit graph; protocol and UI strings. Shared by the client and `kuaid` |
| `crates/fr-channel` | Repository channel: in-process for local repositories, over SSH to `kuaid` for remote ones |
| `crates/fr-ui` | The UI base: settings, hosts and presets, key bindings, themes and fonts, notifications, windows, shared widgets and dialogs; state shared by all windows |
| `crates/fr-term` | The built-in terminal |
| `crates/fr-git` | The Git page: history, changes, files, branches and submodules, merge and rebase; the repository list, clone |
| `crates/fr-chat` | The chat view: shows an AI program running in a terminal as a chat |
| `crates/fr-plugin`, `plugins/` | Plugins: `fr-plugin` is the protocol between `kuaid` and a plugin (JSON-RPC over standard input and output); `plugins/builtin/` is compiled into `kuaid` (Claude Code, Codex, OpenCode, Antigravity CLI, pi, GitHub, GitLab, file preview, notifications, triggers and more), `plugins/official` is the [official plugin source](https://github.com/finmoor/kuai-plugins-official) (a submodule: CodeBuddy Code and other AI programs, and one for each extension point). See `plugins/README.md` |
| `crates/fr-tasks` | Scheduled tasks |
| `crates/fr-ssh` | The Remote page |
| `crates/fr-app` | The client program: windows and workspaces, the sessions page, host management, settings, updates; puts the crates above together |
| `crates/kuaid` | The resident program `kuaid` and the command line `kuai` for Linux and Windows hosts: runs git, hosts terminal sessions; the command line is in `src/cli/` |
| `crates/fr-web`, `web/` | The web page: `fr-web` is the core compiled to WebAssembly (shares `fr-core` with the client; the session list, chat layout and scheduled tasks live in `crates/fr-front`, shared with the Android client), `web/` is the UI (TypeScript, Preact, xterm.js); built into `kuaid` and served by its gateway (`crates/kuaid/src/web/`) |
| `crates/fr-mount` | Maps a directory on a host to a drive letter or folder (WinFsp on Windows, FUSE on Linux) |
| `tools/` | Packaging, installer script, UI test scripts |

The "开发" section of the [Chinese README](README.md#开发) has the full notes on building, testing and releasing.

## License

Copyright © 2026 Finn. Licensed under the [GNU General Public License v3.0](LICENSE) or later: you may use, modify and redistribute it freely, but anything you distribute that is modified from or built on Kuai must also be released under the GPL, with its source code. The plugin SDK in `plugins/sdk/` is under the [MIT license](plugins/sdk/LICENSE), and code generated by `kuai plugin new` is yours to use as you like, so you choose the license of your plugins. The UI icons are [Lucide](https://lucide.dev) (ISC license), brought in by gpui-kit. Operating system logos come from [Simple Icons](https://simpleicons.org) (CC0). Third-party libraries and their licenses are listed in `THIRD-PARTY-LICENSES.txt` in the release package.

Claude Code, Codex, Fork, VS Code and other names belong to their respective owners; Kuai is not affiliated with them.
