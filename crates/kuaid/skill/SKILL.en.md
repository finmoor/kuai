---
name: kuai
description: "Use the kuai command to control the Kuai daemon on this host: list, inspect, create, send input to, and close terminal and chat sessions; read output from other terminals; create Claude Code, Codex, OpenCode, and Antigravity chat sessions to delegate tasks and wait for replies; run long-running commands in a terminal the user can see and wait for them to finish; manage scheduled tasks, archives, repositories, projects, presets, hosts, port forwarding, plugins, and notifications; view and create merge requests; convert Word and Excel files to text; check quotas and models. Use --host for other hosts. Use this skill in a session opened by Kuai (KUAI_TERM is set), or when the user mentions Kuai, other terminals or sessions, delegating to other AIs, scheduled tasks, merge requests, port forwarding, plugins, or quotas."
---

# kuai

`kuai` controls the Kuai daemon (`kuaid`) on the host where the command runs. The daemon stores sessions, scheduled tasks, and lists. The Kuai desktop app displays the same data, and changes appear immediately.

## Basics

- If `kuai` is not found, use `~/.kuai/bin/kuai` (Windows: `%USERPROFILE%\.kuai\bin\kuai.exe`). If it reports that it cannot connect to the daemon, run `kuai daemon start` first.
- Check the help for supported options: `kuai help <command>`, for example `kuai help session send`.
- Add `--json` to parse output. Field names use English snake_case, and streaming output contains one JSON value per line. Timestamps use RFC 3339, except events forwarded as is by `session events` and `at`/`end` of chat history items (milliseconds). Tables are for human readers; their format is not guaranteed. `-q` prints only IDs and nothing for commands without IDs. `fs read`, `task screen`, and `archive show --screen` print content as is and reject `--json` and `-q`. Use `-` as the target of a batch command to read targets from standard input, one per line.
- Exit codes: 0 for success; 1 for failure (including timeouts and programs waiting for approval); 2 for incorrect usage, ambiguous targets, or missing confirmation; 3 for cancellation. Errors go to standard error.
- IDs are the most reliable way to specify an item (session IDs start with `t…`). Names must be unique; ambiguous names produce an error listing the candidates.
- In sessions opened by Kuai, `KUAI_TERM` holds the current session ID, and `--current` refers to it.
- CLI text follows the system language. Set `KUAI_LANG=en` to switch to English. This does not affect `--json`.
- Examples use Bash. In PowerShell, write `id=$(…)` as `$id = …`.

## Rules

- Use inspection commands (`list`, `show`, `capture`, `search`, `runs`, `screen`, `export` (when not writing a file), `status`, `quota`, `models`, `log`, `forge requests`, `fs preview`) at any time.
- Use `send` and `keys` only with sessions you created for the current task or sessions the user explicitly named. Other sessions may be terminals the user is using or AI sessions already doing work.
- Close, delete, or archive sessions or modify user data (presets, tasks, hosts, SSH hosts, proxies, notification channels, hosting platforms, MCP servers, etc.) only when the user explicitly specifies the target. Outside a terminal, commands that close or archive sessions, delete (files, worktrees, list entries, saved passwords), or overwrite existing files require `--yes`; otherwise they refuse to run and exit with code 2. Add it only after the user explicitly agrees. Preview the changes first with `--dry-run` where supported.
- Keep sessions you create after you finish so the user can inspect them in Kuai. Close them only when the user asks.
- Install or enable plugins (their code runs as the user), turn on web access, create merge requests, or send test notifications (other people see them) only at the user's request.
- Pass passwords and passphrases through standard input (`--stdin`). Do not put them in command-line arguments, files, or output. Where they can only be typed in (passwords among `name=value` fields), have the user run the command in a terminal.
- `kuai daemon stop` closes all sessions on this host (terminals running an AI program are kept asleep). Run it only if the user explicitly asks. `restart` and `upgrade` preserve sessions but still require the user's approval.

## Sessions

Every session is a terminal: either a regular terminal (`terminal`) or an SSH connection (`ssh`). Once Kuai recognizes the conversation of Claude Code, Codex, OpenCode, Antigravity CLI, or a program supported by a plugin running in a terminal, the session counts as a chat (`--kind chat`; its JSON has `talk`): `send` and `capture` work on the conversation, or on the terminal screen when you add terminal options such as `--enter` or `--area`.

```sh
kuai session list --json        # --kind terminal|ssh|chat, --repo <repo>
```

Common fields: `term` is the ID; `kind`; `label` is the name shown in the list; `cwd`; `alive`; `state` is what it is doing (`running`: the AI program is working, `waiting`: it is waiting for someone, `idle`: anything else, `asleep`, `closed`); `program` is the AI program in it; `programs` lists running programs other than the shell; `last` is the last line; `idle_ms` is the number of milliseconds since the last output; `talk.status` is the chat status (`starting`, `idle`, `running`, `waiting` for approval, `stopped`, `failed` to start, `unsent` if the first message was not sent: the reason is in `talk.error`; retry with `kuai session restart <session>`); `slept` means the terminal is sleeping (the AI program ended, the screen is kept, `programs` is the program from before; `waking` while resuming, `failed` is why the last resume didn't connect).

`capture` works on a sleeping session as usual (the transcript of a chat, the saved screen of a terminal); `send` and `keys` resume it: the original conversation is reconnected and the typed text is passed on once the program is ready. To resume without typing, use `kuai session wake <session>`.

Inspect the contents of other sessions:

```sh
kuai session capture <terminal>                                        # Current screen
kuai session capture <terminal> --area history -n 200 --join-wrapped   # Last 200 lines of scrollback, joining wrapped lines
kuai session capture <chat> -n 20                                      # Chat: last 20 messages
kuai session search '<text>' -n 10 --json                              # Search all chats saved by the AI programs, newest first; --program <program>
```

Run commands in a terminal the user can see (tests, builds, development servers, etc.), not in your own background process:

```sh
id=$(kuai session new -q --cwd <dir> --name <name>)
kuai session send "$id" 'npm test' --enter --wait --timeout 10m   # Wait for the command to finish and print new output
kuai session send "$id" 'npm run dev' --enter                     # Omit --wait for commands that keep running (dev servers, REPLs, AI programs)
kuai session capture "$id" --area history -n 100
kuai session keys "$id" Ctrl+C
```

- `--wait` (terminal): Wait for all programs started by the command to exit and for output to stop, then print the output produced since sending the command. `--timeout` counts from before sending (including waiting for the shell to be ready); when it expires, print the output so far and exit with code 1. Commands that do not start a program, such as PowerShell's `Start-Sleep`, count as finished 1 second after their output stops, or after 5 seconds if they print nothing. If a program is already running in the terminal (an AI program, ssh, or a REPL), send the text as input to that program and wait until it has produced no output for 5 seconds. For a sleeping terminal, timing starts once it is restored; if restoring fails, the reason is printed and the exit code is 1.
- To run a command when creating a terminal: `kuai session new -q --cwd <dir> -- <command>` (does not wait). For another shell, add `--shell <id>` (see `kuai session shells`).

Send input to a terminal:

```sh
kuai session send <terminal> '<text>' --enter    # Pastes by default; --no-paste types one character at a time
kuai session keys <terminal> Up Enter            # Key names include Enter, Esc, Tab, Shift+Tab, Up, Ctrl+C, F5, and a; if any key is unrecognized, none are sent
```

Create a terminal from a preset: `kuai session new --preset <preset>` (see `kuai preset list` for presets); `--preset` alone uses the default preset. If the preset runs an AI program, you can include a first message: `kuai session new --preset <preset> '<first-message>'`. Without a preset or command, only a shell opens.

Delegate a task to another AI and wait for its reply:

```sh
kuai session new --chat codex --cwd <dir> --name <name> '<task-description>' --wait   # The ID goes to standard error: Created t…
kuai session send <chat> '<follow-up>' --wait
```

- `--chat` accepts a program that supports chat (`claude`, `codex`, `opencode`, `agy`, or `plugin-name/id` for one supported by a plugin) or the name of a preset that runs one. Open other programs in a terminal (`kuai session new --preset <preset>`).
- `--wait` prints only what follows your message in the turn that contains it (with `--json`, one item per line, limited to that turn); replies to earlier queued messages or to messages from others are excluded. `--timeout` counts from sending the message.
- Set the model with `--model`, reasoning effort with `--effort`, speed tier with `--tier`, and permission mode with `--mode`: `supervised` asks every time, `edits` auto-accepts edits, `plan` is read-only planning, `auto` is automatic, and `full` grants full access. Defaults: `full` for Claude (`auto` as root), `auto` for Codex, `edits` for OpenCode, and the program's own setting for others; a mode set in the preset's command takes precedence. Check what is available on this host with `kuai models <program-or-preset>`. `--chat` and `models` look up presets first, then program names.
- State in the task description whether file changes are allowed and what may be changed. Use `--mode plan` if you only need findings (Codex has no plan mode; say in the task description that no changes are allowed).
- For long tasks, omit `--wait` (or add `--timeout`). Later, check `talk.status` in `kuai session show <chat> --json`. Once it is `idle`, retrieve the reply with `kuai session capture <chat> -n 20`.
- Messages sent while the program is working wait until the current step finishes. To deliver them right away: `kuai session push <chat>`. The running command continues in the background (Claude Code and OpenCode; not needed for Codex, which takes them right away).
- Stop the current turn: `kuai session cancel <chat>`.
- When the program is waiting for approval (`talk.status` is `waiting`), `--wait` stops and exits with code 1. Tell the user to handle it in Kuai. Do not approve on their behalf.
- If the turn fails or is stopped, `--wait` exits with code 1.
- To ask a chat something without interrupting its work: `kuai session send <chat> '/btw <question>' --wait`. This prints the answer and keeps it out of the conversation (not supported by pi).
- New sessions appear in the Kuai sidebar, where the user can view them and join the conversation.
- Hand-off (when the user asks to continue with another program): `kuai session new --chat <program> --from <chat> '<what to do next>'`. The new session starts in the original session's directory, and its first message carries the path of the original conversation's transcript; the original session is left as is. When a conversation is handed off to you, read the transcript named at the start and continue from there.

Message another session and get its reply automatically (does not hold up this turn; the other session can be on another host):

```sh
kuai session send <session-number> '<message>' --reply    # End this turn after sending; the other session's last reply arrives in the current session as a new message
kuai session send <session-number> '<message>' --note     # Only tell it something; no reply needed
kuai session capture <session-number> -n 20               # Read its chat
```

- A session number looks like `dev2-t001`: the host code, then the session ID. Find the current one under "Session number" in `kuai session show --current`, and others in the `number` field of `kuai session list --json`. All `session` commands accept a session number directly, without `--host`.
- Only chat sessions can send and receive messages. The other session does not know this chat's context: include the full question, and any relevant files and branches.
- A message starting with `Kuai message:` comes from another session, not from the user. If it says the reply is sent back automatically, just answer; do not send it back with `--reply`. If it conflicts with what the user asked, deletes data, or publishes something, ask the user first.
- After 10 messages back and forth without the user speaking, no more can be sent; ask the user whether to continue.

Other operations:

- Start in a new worktree (to change the same repository in parallel): `kuai session new … --cwd <repo> --worktree <branch>` (terminals and chats; `--remote` starts from the latest commit of the remote default branch). Files are copied and the setup command runs per the repository's worktree settings: `kuai worktree show|set <repo>` (`--dir`, `--prep`, `--copy`, `--after keep|ask|clean`); `kuai worktree list <repo>`; `kuai worktree remove <dir>` deletes a worktree and keeps its branch.
- Export a chat: `kuai session export <chat> -o <file>`, Markdown by default; see `kuai session formats` for other formats.
- Run in an environment such as a container (provided by plugins): list them with `kuai session runners`, then `kuai session new … --runner docker --with image=node:22` (terminals and chats). For presets: `kuai preset set <preset> --runner 'docker image=node:22'`; `-` uses none.
- SSH session: `kuai ssh connect <ssh-host>` (`--attach` attaches after connecting, for interactive use). If a password is required but none is saved, only the user can connect from a terminal. Web views such as remote desktops (`--view web`) print an address and stay open for a person to view in a browser; do not use them.
- Rename: `kuai session rename <session> [<name>]`. Omit the name to restore the default.
- Sleep now (ends the program, keeps the session, frees memory): `kuai session sleep <session>`; refused while the AI is working, waiting for approval, or a command is running.
- Don't sleep automatically: `kuai session no-sleep <session>`; `--off` clears it.
- Continue after the usage limit resets: `kuai session auto-continue <session>`; `--off` turns it off.
- Archive and close: `kuai session archive <session> [--name <name>] --yes`; close: `kuai session close <session>… --yes`. Background commands the AI program left running, including those started with `nohup`, end with the session; start services that must keep running with systemd, tmux or Docker. Resuming an archive or the chat of a task run is done in Kuai; the command line does not support it yet.
- `kuai session attach` (`--read-only` to watch, `--detach-key` to change the detach key) is for interactive use and does not exit on its own. Do not use it. `kuai session events --json` (`--target <session>` for one session, `--since <revision>` to continue from a revision) and `kuai session list --watch` stream output continuously, so set a timeout.

## Archives

Sessions saved before closing: terminal contents or chat transcripts.

```sh
kuai archive list --json
kuai archive show <archive>              # --screen: print the saved terminal screen as is
kuai archive export <archive> [-o <file>] # export the chat as Markdown; prints it without -o
kuai archive rename <archive> <name>
kuai archive delete <archive>… --dry-run
```

## Scheduled Tasks

At the scheduled time, Kuai creates a session on this host, runs the selected preset, and sends the first message. Schedules use this host's time zone by default.

```sh
kuai task list --json
kuai task show <task>
kuai task runs [<task>] -n 10 --json    # Runs
kuai task screen <run>                  # Terminal screen at the end of the run
kuai task export <run> [-o <file>]      # The AI program's whole chat in this run, as Markdown
kuai task step <run> 2                  # Output of step 2; omit the number to list the steps
kuai task answers <run>                 # what was answered automatically, and by which rule
kuai task stop <run>                    # stop the run; if it is waiting to retry, cancel the retry
kuai task redo <run>                    # retry the failed step after the run (such as opening a pull request) without running the task again
kuai task kinds --json                  # Available task types and steps, and their fields
kuai task triggers --json               # Available triggers and their fields
kuai task run <task> --wait             # Run now and print the last line once the command ends or the AI program has replied
kuai task enable|disable <task>…
kuai task add --name <name> --preset <preset> --prompt '<first-message>' --repo <repo> --schedule 'weekdays 09:00'
kuai task set <task> <options-to-change>
kuai task delete <task>… --yes          # Delete the runs too
```

- `--schedule`: `manual`, `hourly`, `daily 09:00`, `weekdays 09:00`, `weekly 1,3,5 09:00`, `once 2026-12-24 09:00`, or a cron expression.
- `--tz`: time zone for `--schedule`, such as `Asia/Shanghai`; `host` means this host's time zone (default for new tasks). Use it when the user gives times in their own time zone and the host is in another one.
- `--on <trigger> --with <name>=<value>`: run on a trigger, such as `--on file --with path=/srv/data` (files changed) or `--on git --with repo=<repo>` (new commits on the remote); `--on -` removes it.
- `--before <step>`, `--after <step>`: steps before and after the run, repeatable, run in order. `'command npm ci'`, `'check git diff --quiet'`, `'worktree remote'` (before only), or `'plugin-name/id name=value'`. They replace the existing steps; start with `+` to append instead, or use `-` to clear. Steps after the run only run when it succeeds.
- `--job 'command <command>'`, `--job 'plugin-name/id name=value'`: run a command or a plugin's task directly instead of an AI program; exit code 0 means success.
- `--runner 'plugin-name/id name=value'`: run in an environment; `preset` (default) follows the preset, `-` uses none. Steps still run on the host.
- When nobody is there to answer (all off by default; anything not listed waits for the user): `--answer-within 2h` (how long to wait for an answer before ending the run); `--on-quota wait|stop` (when the usage limit is reached, continue after the reset or end the run); `--retry 2 --retry-every 10m` (retry failed runs); `--answer '<type> <pattern> = <answer>'`: automatic answers, repeatable; `deny` takes precedence, the rest are matched from top to bottom, `*` matches any text, e.g. `'command npm test* = allow'`, `'edit .env* = deny'`, `'web docs.example.com = allow'`, `'question commit now = no'` (`first` chooses the first option). Commands joined with `&&` and the like are allowed only when every part is allowed. `+` appends and `-` clears, as above. Add allow rules only within what the user has explicitly agreed to.
- Other options: `--model`, `--effort`; `--confirm default|read-only|accept-edits|auto|skip-all` (when the program requires approval); `--check <command>` (pre-run check: skip the run, without starting the program, when it exits non-zero); `--worktree no|head|remote` (create a worktree for each run); `--trust yes|no` (trust the working directory on the program's behalf); `--keep N` (keep the sessions from the last N runs; 0 keeps all; not used for interactive AI programs, which end after 10 idle minutes); `--missed catch-up|skip` (missed runs: catch up on the latest one, or skip them; when the host restarts during a run, `catch-up` continues it in the same AI session after startup, and `skip` marks it as interrupted); `--overlap skip|run`; `--notify-done yes|no` (also notify when a run finishes; confirmations and failed starts always notify); `--enabled yes|no`; `--command` (custom command to run); `--from <json-file>`. Some options accept `-` to clear the value or use the default. See `kuai help task add`.

## Repositories, Projects, and Presets

These are lists in Kuai. Adding or removing entries does not move or delete directories. `repo status`, `fetch`, and `pull` check, fetch, and pull (fast-forward only) the listed repositories in bulk; use `git` directly for anything else.

```sh
kuai repo list | add <dir>… | remove <repo>… | rename <repo> [<name>]   # add registers the Git repository root
kuai repo status [<repo>…]                       # Branch, changes, commits ahead/behind upstream
kuai repo fetch [<repo>…] [--prune] | pull [<repo>…]   # All listed repositories when omitted
kuai repo message [<repo>] [--amend]             # Have an AI program write a commit message for the staged changes; prints it without committing, uses its quota
kuai oneshot status | set <program or preset> [--model <model>] [--effort <level>] [--tier <speed>] | clear   # The program that writes commit messages and tidies memories
kuai project list | show <project> [--note] | rename <project> <name> | delete <project>…   # --note: what AI programs are told when a session starts
kuai project add <name> [--start <start-dir>] [<other-dir>…] | start <project> <dir>
kuai project add-dir <project> <dir>… [--about <text>] | remove-dir <project> <dir>…   # --about says what the folder is for; updates folders already in the project
kuai preset list | show <preset> | add | set <preset> | delete <preset>…
kuai preset default [<preset> | --none]
```

A project is a start folder plus other folders (Git repositories, folders inside them, or plain folders). When a session is opened in the start folder, the AI program knows the project's folders and can read and write them, with no extra options; repositories nested inside the folders are listed automatically. Changes apply to open sessions after a restart.

A preset defines the command to run when creating a terminal: `--name`, `--command` (the command to run in the shell), `--resume` (the command to resume the previous chat), `--hosts all|none|<host>,…` (the hosts it is used on, all by default; `-` is the host the command runs on), `--program <id>|auto|none` (the AI program the command runs when it is a wrapper script or alias, such as `claude`; detected from the command by default), `--home <dir>` (the program's config directory, that is `CLAUDE_CONFIG_DIR` or `CODEX_HOME`; a different directory is a different sign-in), `--from <json-file>`. Built-in presets accept only `--hosts` and cannot be deleted. Hosts share one set of presets; a host where the default preset is not used runs the first one in its list. Use `preset default` to view or set the default preset, run by New Terminal on the desktop and by `session new --preset`.

## Merge Requests

Support for GitHub and GitLab comes with Kuai; other hosting platforms need a plugin. If one is reported as not installed or not enabled, tell the user. Pull requests on GitHub are merge requests here.

```sh
kuai forge requests [--repo <repo>] [--branch <branch>] [--state open|merged|closed|all] --json   # Open ones in the repository of the current directory by default
kuai forge checks [<commit>…] [--repo <repo>] --json      # Checks (CI) of commits, HEAD by default
kuai forge create --title '<title>' --body - [--source <branch>] [--target <branch>] [--draft] < body   # The source branch must already be pushed
kuai forge list [--check] | test <host-name>              # Platforms in use, and whether their tokens can sign in
kuai forge types | set <host-name> --forge <platform> | delete <host-name>   # For self-hosted ones, which platform it is; the user enters the token in Kuai
```

## Hosts

Hosts in the Kuai host menu are accessed over SSH and each have their own `kuaid` installation. The list syncs between hosts: adding or removing one changes it on all of them.

```sh
kuai host list | show <host>
kuai host add <name> <target> | set <host> | delete <host>…   # Target: user@host, ssh://user@host:port, or an alias in ~/.ssh/config
kuai host test <host>                                        # Test the connection without installing or starting kuaid
kuai host code [<code>]                                      # This host's code (the first part of session numbers); add a code to change it, or - for a random one
kuai host secret set <host> --stdin | delete <host>…          # Login password or private key passphrase; can only be saved or deleted
kuai host forward <host> <port> [--listen <port>]             # Forward a port on the host; press Ctrl+C to stop
kuai host invite [--address <public address>]                 # Create a join code and wait for a new host, valid for 10 minutes; run it in the background
kuai host join <join code> [--from <user@host:port>]          # Add this host to the list of existing hosts
kuai host allow <host> [--code <device code>] | deny <host>   # Let it connect to other hosts, or stop it
kuai host ask [--cancel] | leave                              # Ask to let this host connect to other hosts; leave the list
kuai host succeed <new host> --from <old host>                # A reinstalled host that rejoined takes over from its old entry; use - when the new host is this one
kuai host renew                                               # Give a cloned host a new ID and leave the list
```

- `invite`, `join`, `allow`, `deny`, `ask`, `leave`, `succeed`, `renew`, and `delete` change which hosts can log in to which. Run them only when the user explicitly asks, and never write a join code to a file or share it.
- Add `--host <host>` to run a command on that host, for example `kuai --host dev session list`. Refer to B under A in the list as `A>B`. Path arguments (relative paths and `~`) are resolved against that host's home directory; `--from <json-file>`, `ssh import <source> <file>`, `ssh export <file>`, `ssh key import <file>`, and `api --input`/`--output` read and write files on the computer running kuai. `daemon upgrade` does not support `--host`. Do not combine `--host` with `--current`.
- Host options: `--jump` (jump host), `--identity-file`, `--forward-agent yes|no`, `--password-auth yes|no`, `--start-dir`, `--auto-connect yes|no`, `--enabled yes|no`, `--from <json-file>`.
- Hosts reached without SSH (WSL comes with Kuai; containers and others are provided by plugins): `kuai host add <name> --reach docker-reach/docker --with container=web`; see `kuai plugin reaches`.
- `host forward` listens on the host running the command (with `--host`, that host, as the output says). It does not exit on its own. Run it in the background with a timeout and stop it when done.

## SSH

Data on the Remote page in Kuai. Connections originate from this host; the data syncs with the hosts in its list (see Sync).

```sh
kuai ssh host list [--group <group>] | show <host> | add <name> <target> | set <host> | test <host> | delete <host>…
kuai ssh group list | add <name> [--parent <group>] | set | rename | move | delete
kuai ssh secret list | set <host> --stdin | delete <host>…    # List only hosts with saved passwords; passwords cannot be retrieved
kuai ssh forward list | add <name> | set | start <forward>… | stop <forward>… | delete <forward>…
kuai ssh snippet list | add <name> <command> | set | delete
kuai ssh key list | show <key> | new <name> [--type ed25519|rsa] | import <file> | rename <key> <name> | install <key> --to <host> | delete <key>…
kuai ssh key scan | adopt <file-name> [--from <host>]        # private keys in each host's ~/.ssh not yet imported
kuai ssh import                                    # list programs on this host to import from
kuai ssh import <source> [<file-or-folder>] [--dry-run] [--update] [--groups source|none] [--into <group>]
kuai ssh export <file> [--format kuai|openssh|csv] [--group <group>] [--hosts <host>…] [--passwords] [--keys] [--stdin]
```

- Import sources: `ssh-config`, `xshell`, `putty`, `mobaxterm`, `securecrt`, `finalshell`, `windterm`, `tabby`, `winscp` (without a file, reads the sessions the program saved on this host, including saved passwords), and `electerm`, `csv`, `kuai` (a file is required). Existing hosts (same address, port and username) are skipped; `--update` updates them. Run `--dry-run` first.
- Export: only a Kuai file can include passwords or keys; pass the passphrase with `--stdin`. All hosts are exported by default.

- Target: `user@host`, `ssh://user@host:port`, or an alias in `~/.ssh/config`. Host options: `--group`, `--jump`, `--key <key>`, `--route auto|direct|<host>`, `--forward-agent yes|no`, `--password-auth yes|no`, `--start-dir`, `--run <snippet>`, `--note`. Without a key, the group's key is used, then whatever ssh itself uses (`~/.ssh`, ssh-agent). After `ssh key install`, a host without a key of its own switches to the installed one. The connection path is automatic by default: direct first, then through other hosts in the list.
- Without SSH (Telnet, FTP, VNC, containers, etc., provided by plugins): `kuai ssh host add <name> --connect telnet/telnet --with host=10.0.0.5`; see `kuai plugin connects`.
- Port forwarding: `--via <ssh-host> --kind local|remote|dynamic --port <listen-port> --target <host:port>`. `local` listens on a port on this host and forwards to the SSH host side; `remote` does the reverse; `dynamic` is a SOCKS5 proxy. For example, forward port 3000 on the SSH host dev to this host:

  ```sh
  kuai ssh forward add web --via dev --kind local --port 3000 --target 127.0.0.1:3000
  kuai ssh forward start web
  ```

- `ssh key new --passphrase` requires interactive input. Do not use it. `ssh key install` may prompt for a password.

## Sync

The hosts in the list share one set of settings: data on the Remote page, plugins, presets, notification channels, hosting platforms, MCP servers, quota and sleep, and so on, including passwords and tokens. A change or deletion on one host applies to all of them; offline hosts catch up when they come back.

```sh
kuai sync status --json                       # Sync status of each host, and changes not yet applied
kuai sync now                                 # Sync immediately
```

## Files

```sh
kuai fs list [<path>] [-a] | stat <path> | read <path> | delete <path>… [--dry-run]
kuai fs write <path> [--create] < content   # Write from standard input and replace the file only when done; overwriting needs confirmation; --create fails if it exists
kuai fs rotate <path> [90|180|270]         # Rotate a JPEG, PNG, or BMP image clockwise and save it in place without quality loss; 90 by default
kuai fs preview <path> [--agent]           # Convert Word, Excel, PowerPoint, CSV, etc. to text; --agent truncates it to a suitable length
kuai fs preview <path> --diff              # Compare two versions: working tree and index; or --staged, --commit <commit> [--from <commit>]
kuai drop list --json                      # Files the user dragged or pasted into terminals (such as images), newest first, with paths
kuai drop delete <name>… --yes
```

Check `drop list` first when the user says “the image I just sent” or “the file I just dragged in.”

## Plugins

Plugins add features to Kuai: more AI programs, file previews, connection types, run environments, task steps, notification channels, menu commands, pages, and so on. They are installed on each host. Those that come with Kuai (marked built-in in `plugin list`) need no installation and cannot be removed.

```sh
kuai plugin list | show <plugin>                    # Installed plugins and what each provides
kuai plugin search [<text>] [--refresh]             # Plugins in the library; show also works for those not installed
kuai plugin add <name, directory, or git URL>… | enable <plugin>… [--hosts all|<host>,…] | disable <plugin>   # A plugin runs only after it is enabled; without hosts `enable` applies to this host, and `disable` applies to all hosts; add --source <source> if several sources have the name. With several, one failure does not stop the others, and the exit code is nonzero
kuai source list | add <address> | remove <source>   # Where plugins, skills and MCP servers come from: Git repositories, MCP registries, websites, folders on the host. Kuai does not review third-party ones; add or remove only at the user's request
kuai plugin outdated | update [<plugin>…] | remove <plugin> [--data]   # Without names, update covers every plugin with a new version; one that asks for more permissions must be enabled again
kuai plugin auto-update [on|off]                    # Update official plugins automatically, on all hosts; change only at the user's request
kuai plugin config <plugin> [<name>=<value>…]       # View or fill in settings
kuai plugin commands [<place>]                      # Menu commands; to run one:
kuai plugin run <plugin-name/command> --repo <dir>  # Or --file, --session, --commit, --branch, --link, --app
kuai plugin view <plugin-name/page>                 # A plugin's page or panel, as text
kuai plugin programs | use <program or .extension> <plugin|auto>   # Which plugin provides an AI program or opens a file type
kuai plugin context [--cwd <directory>] [--program <program>] # What plugins add to the start of AI sessions, and why any was left out
kuai plugin log <plugin> -n 50                      # Messages sent and received, standard error
```

To write one: `kuai plugin new <dir>` creates a working plugin, `plugin check <dir>` checks it, `plugin call <dir> <method> '<json-params>'` asks it directly without installing, and `plugin dev <dir>` runs it in development mode (with the user's approval). The manifest and messages are documented at <https://github.com/finmoor/kuai/tree/main/plugins>.

## Proxy, Quotas, Models, Notifications, and Daemon

```sh
kuai proxy status | set <address> | clear                    # HTTP proxy for new sessions, programs, and git on this host; change only at the user's request
kuai quota [--provider claude|codex|agy] [--refresh] --json   # Subscription quota: check what remains before delegating tasks
kuai quota status | enable [--every <minutes>] | disable       # Whether and how often usage is checked; change only at the user's request
kuai quota auto-continue [on|off]                             # Continue stopped sessions after the reset; change only at the user's request
kuai quota reset <program-or-preset>                           # Use one limit reset; it cannot be undone. Only when the user explicitly asks
kuai models <program-or-preset> [--refresh] --json            # Available models, reasoning effort, speed tiers, and permission modes
kuai programs [--refresh] --json                               # Versions, updates, and sign-in status of the AI programs
kuai notify list | types | kinds                               # Notification channels (webhook, Telegram, etc.), the types you can add, and what they send
kuai notify add <type> <name>=<value>… --name <name> --on ask,task_failed | set <id> | test <id> | remove <id>
kuai system [--all] --json                                     # CPU, memory, disks, network, GPUs, and processes of this host; --all: every host in the list
kuai system processes [<query>] [--by-memory] --json           # All processes: CPU, memory, ports, and the session that started each
kuai system ports [<query>] --json                             # Listening TCP ports, with their process and session
kuai system end <PID>… --yes                                   # End processes; only ones you started, or that the user explicitly named
kuai ssh system <host> --json                                  # The same for an SSH host (Linux only)
kuai ssh file list <host> [<path>] | stat <host> <path>          # Files on an SSH host; paths are relative to its home directory
kuai ssh file get <host> <path> [<target>] | put <host> <path> [<target>]   # Download or upload files and directories; add --yes to overwrite
kuai ssh file mkdir <host> <path> | rename <host> <path> <new-path> | chmod <host> <mode> <path> | delete <host> <path>…
kuai status                                                 # Version, uptime, terminals, tasks, and autostart
kuai paths | version
kuai log [-f] [-n 100] [--since 10m]
kuai autostart status | enable | disable
kuai web status | enable [--port <port>] | disable | login | revoke <browser>   # Use Kuai on this host from a browser; login prints a one-time sign-in code
kuai awake status | enable | disable                         # Prevent this host from sleeping while AI works; change only at the user's request
kuai tray status | enable | disable                          # Show an icon in the Windows notification area; change only at the user's request
kuai sleep status | enable [--after <minutes>] | disable     # Put idle AI sessions to sleep (terminals running an AI program; typing resumes the conversation); change only at the user's request
kuai daemon start | stop | restart | upgrade
kuai daemon password status | set [--stdin] | clear         # Windows hosts: the Windows password the daemon uses when nobody is signed in; change only at the user's request
```

## Skills

Install a skill once and Kuai puts it in the directory each program reads. Skills sync between hosts, except those left in a folder that is not in a Git repository.

```sh
kuai skill list --json                        # Skills, the programs that use them, those in each program's own directory, and directories used with install
kuai skill add <source> [--skill <name>]      # Source: owner/repo on GitHub, a Git URL or a directory on the host (kept in place; --copy copies it). Lists them when there are several and no --skill
kuai skill search <keyword> --json            # Search all sources; let the user choose when unsure
kuai skill show [<name>]                      # Print a skill, or this one without a name
kuai skill on|off <name> <program>            # Programs: claude, codex, opencode, agy, pi. Change only when the user asks
kuai skill update [<name>…]                   # Only when the user asks
kuai skill adopt <name|folder>… [--move|--stay]   # Manage skills already in program directories: links stay in place by default, others move to Kuai. Only when the user asks
kuai skill remove <name>                      # Also works for a program's own skill, with a backup
kuai skill install|uninstall <dir>…           # Put this skill in a directory of another program
```

- Add skills only when the user asks. One added from a session started by Kuai stays off until the user allows it; point them to Settings › Skills.
- When the output lists lines to look at (downloading and running programs, reading credentials, deleting files), stop and tell the user. Do not add `--anyway` yourself.

## MCP Servers

Add a server once and every AI program started by Kuai can use it; the list syncs between hosts. Servers configured in a program itself keep working and win over one with the same name.

```sh
kuai mcp list --json                          # Servers, the programs they are on for, the last check, and those configured in each program
kuai mcp add [--name <name>] <url>            # Headers: --header <name>=<value>
kuai mcp add [--name <name>] <command> <argument>…   # Environment variables: --env <name>=<value>, before the command
kuai mcp check [<id>]                         # Connect once and list the tools; a URL that answers 401 shows "Sign-in required". Exits with 1 if any server is not available
kuai mcp on|off <id> <program>                # Programs: claude, codex, opencode, agy, pi. Change only when the user asks
kuai mcp search <keyword> --json              # Search all sources; let the user choose when unsure
kuai mcp login <id>                           # Prints a URL for the user to sign in with a browser, and waits; all programs share the sign-in
kuai mcp logout <id>                          # Only when the user asks
kuai mcp adopt <name>… [--move|--stay]        # Manage servers configured in the programs themselves. Only when the user asks
kuai mcp remove <id>                          # Use the name for one configured in a program; the file is backed up first
kuai mcp update <id>                          # Update one added from a catalog; shows the new command first. Only when the user asks
```

- Add one only when the user asks. A server added from a session started by Kuai takes effect after the user allows it in Kuai: point them to Settings › MCP. Only the user can turn servers on or off, or remove them.
- For secrets give only the name (`--env API_KEY`, `--header Authorization`); the user runs the command in a terminal and enters the value. Never put it in the command.
- New sessions get the change; sessions already open need a restart.

## Project Memory

One set per project, shared by all AI programs. Every host keeps a full copy; hosts that are offline catch up later. It is off until the user turns it on, and then covers all hosts and every project. Sessions then have it directly: Claude Code through its own memory directory, other programs through the `kuai_memory` tools. The commands below view and manage it from outside a session, for the project of the current directory, or of `--dir <dir>`.

```sh
kuai memory list --json                       # Memories of this project; projects lists every project on all hosts
kuai memory search <keyword>                  # Archived ones included
kuai memory read <name>                       # Prints the revision and the text
kuai memory save [<name>] --about <text> [--type feedback|user|project|reference] [--rev <rev>] [--only <host>] < text
kuai memory archive|restore <name>…
kuai memory only <host> <name>…               # Use on one host only: - for this one, all for every host
kuai memory peers                             # Projects on every host, and which ones share with this one
kuai memory on [--import copy|none] | off     # One switch for all hosts. Only when the user asks, as are the next four
kuai memory range all|picked                  # Every project, or only the picked ones
kuai memory use | skip                        # Use it in this project, or not
kuai memory use | skip --program <program>    # Whether this program uses it, in all projects
kuai memory share <n>…                        # Share with these from peers, and with no others; share --none for no one
kuai memory tidy [--own | --session <session>]   # Tidy with AI; spends the user's quota, so only when the user asks
kuai memory result | undo [<n>…]              # What the last tidying changed, and undoing it
kuai memory remove <name>…                    # Only when the user asks
```

- Record only what later sessions need and cannot see in the code or git history: what the user asked for (with their words), decisions and reasons, causes that took effort to find. No secrets or personal data.
- Add `--only -` when it holds only on this host: absolute paths, local tools and addresses. Name another host if it holds only there.
- Changing a memory needs `--rev`. If it has changed since, read it again, merge and save.

## Direct API Calls

For features without a corresponding command, use `kuai api <method> '<json-params>'`. It outputs JSON; `--input <file>` sends data with the request and `--output <file>` saves the response data. Method names use `object.action`, for example `session.list`, `chat.caps`, and `task.get`. PowerShell 5.1 strips quotes from arguments, so pass the JSON through standard input instead: `'{"agent":"codex"}' | kuai api chat.caps -`.
