# Changelog

[简体中文](CHANGELOG.zh-CN.md) · [Download releases](https://github.com/finmoor/kuai/releases)

<!-- Write new entries in English, one user-visible change per "- " line.
     Prefix Android-specific changes with "Android: " so the mobile app lists them first.
     Write the same entry, in the same place, in CHANGELOG.zh-CN.md.
     tools/release-notes.ps1 reads Unreleased for previews and the version heading for stable releases. -->

## Unreleased

- New projects: a start folder plus any other folders. Open a session in the start folder, and Claude Code, Codex, OpenCode, Antigravity and pi all know where the other folders are and which rule files to read before changing them, and can edit them directly. Repositories nested inside another repository are listed automatically.
- `kuai workspace` is now `kuai project`. It can set the start folder, add folders that are not Git repositories, and describe each folder.
- All your hosts now share one set of settings: appearance, terminal, shortcuts, notifications, presets, plugins, MCP servers, skills, memory, Git hosting platforms, quota and sleep. Change something on any host and it applies to all of them; hosts that are offline catch up later. The Sync page and all sync switches are gone.
- Settings and Manage This Host are split by what they affect. Everything shared is in Settings, which shows how many hosts it applies to. Manage This Host keeps only what belongs to that host, such as its repositories, AI programs and connection.
- Choose the hosts a preset or plugin is used on right in the list. This replaces the separate Show and Enable switches, and Copy to Another Host.
- Settings that differed between hosts are combined on first start after updating: every preset, plugin and server is kept and stays on the hosts that used it, and single settings such as the theme follow the hosts already sharing them. The previous settings are saved in `~/.kuai/backup`.
- Deleting something shared removes it from all hosts. A deleted preset can be restored from the notice that appears.
- New Chat page in Settings with the chat font, size and what to show when opening an AI session.
- The Memory page lists projects by host. Filter by host without leaving the page.
- The Skills and MCP pages show what each host has on its own, such as skills and servers set up directly in an AI program. Pick a host above the list to see only its items.
- Update all plugins at once from the Plugins page, or let official plugins update automatically. Plugins stay enabled after an update unless the new version asks for more permissions. Also available as `kuai plugin update` without a name and `kuai plugin auto-update`.
- Plugin settings that differ between hosts, such as file paths, have one box per host. Fill them in for all hosts in one place, including hosts that are offline.
- Prompts saved with the Prompts plugin are shared by all your hosts. Plugins can share their own data the same way.
- Allowing Kuai to write Antigravity's MCP settings file now applies to all your hosts.
- The default shell for Windows hosts can also be chosen in the browser, and Settings says which hosts do not have it installed.
- Searching in Settings finds the individual setting, including those under Manage This Host, and takes you to its row. Quick Open finds them too.
- Presets can appear only in right-click menus, without being listed under New Terminal.
- `kuai sync` now only has `status` and `now`. Use `--hosts` with `kuai preset add`, `kuai preset set` and `kuai plugin enable` to choose hosts.
- Open a host's desktop, terminal or files without switching the window to it. Click the icon next to a host in the host menu: Windows hosts open their desktop, other hosts a terminal, in a tab in the title bar. Switching pages or hosts keeps the connection; closing the tab ends it.
- Remote desktop on Windows now uses the control built into the system, the same one as Remote Desktop Connection, so there is no need to add the host again or install a plugin. It connects directly when possible and through SSH otherwise, follows the window size, and has full screen, all displays, sound, clipboard and local drives.
- Windows hosts on the Remote page that connect over SSH also have a desktop button, which opens the desktop through SSH.
- Move a host's connection to its own window to see it next to your sessions or on another display. The desktop stays connected.
- New MCP page in Settings. Add an MCP server once, and Claude Code, Codex, OpenCode, Antigravity and pi sessions started by Kuai can all use it. MCP servers already set up in those programs keep working.
- Add an MCP server by pasting a URL, a command or a JSON configuration from its documentation, or pick a common one from the list. Kuai checks the connection and shows how many tools it offers.
- Sign in to an MCP server once in Kuai, and all five AI programs can use it. Kuai renews the sign-in by itself, shows when it has expired, and signs out on the server too. If the browser cannot return to Kuai, paste the URL from its address bar.
- Browse the official MCP registry while adding a server. Values to fill in come with the publisher's description.
- MCP servers added from the official registry show when a new version is out. Update in one click after viewing the new command; your arguments and keys are kept. Also available as `kuai mcp update`.
- Choose which AI programs use each MCP server, and limit it to selected projects. Changes apply to sessions started afterwards.
- Let Kuai manage MCP servers already set up in your AI programs. Leave them where they are, so the program or another app keeps maintaining them, or move them to Kuai to edit, turn off and sync them. The original file is backed up before anything is removed from it.
- Antigravity reads MCP servers only from its own settings file, so Kuai asks before adding any to it.
- MCP servers sync between your hosts like presets and plugins. Keys and tokens you enter stay with Kuai and are not written to your AI programs' settings files.
- An AI in a session can suggest an MCP server, which stays off until you allow it.
- The MCP servers section in a session's details now tells the ones provided by Kuai from the ones in your own settings files, and says why one was left out.
- New commands: `kuai mcp list`, `add`, `adopt`, `remove`, `on`, `off`, `check`, `login`, `logout` and `search`.
- New Skills page in Settings. Install a skill once, and Kuai links it into the skills directory of each AI program, so sessions you start from the command line can use it too, and an edit made in one program applies to all of them. Turn it on or off for each program.
- Add skills from a GitHub repository, any Git URL or a directory on the host, or search skills.sh. Read the files before installing; lines that download and run code, read credentials or delete files are pointed out first.
- Check installed skills for updates. Files you changed yourself are kept unless you choose to replace them, and you can view what you changed.
- Let Kuai manage skills already in your AI programs' directories, including ones linked from your own folder or repository. They can stay where they are, with skills you add to the folder later picked up automatically, or move to Kuai. The page also shows about how many tokens skills use at the start of a session.
- An AI in a session can suggest a skill, which stays off until you have looked at it and allowed it.
- Skills sync between your hosts, including ones moved to Kuai from a folder: edit one on any host and the others follow. Skills left in their original folder stay on that host, unless the folder is in a Git repository.
- The kuai skill moved from the Presets page to the Skills page.
- New Sources page in Settings. Add a Git repository, a folder on the host, an MCP registry or a website that publishes skills, and find its plugins, skills and MCP servers grouped by source when adding one. Kuai's own plugins, the official MCP registry and skills.sh are built in.
- New commands: `kuai skill add`, `adopt`, `remove`, `on`, `off` and `update`, and `kuai source`.
- New Memory page in Settings. Claude Code, Codex, OpenCode, Antigravity and pi sessions started by Kuai in the same project share one memory: what you asked for, decisions made and causes found. One switch turns it on for all your hosts, for every project except those you exclude, or only for those you select.
- Turning memory on can import what Claude Code already remembers about your projects. The original files are kept.
- Read, search, add, edit, pin, archive and delete what is remembered, and see which program wrote each entry. Entries that appear to contain a password or key are left out.
- Tidy up memory from recent sessions, by hand or automatically: duplicates are merged, outdated entries are archived and the index stays short. Every change is listed with its reason and can be undone.
- See the progress while memory is being tidied: the sessions in each batch and the changes written so far. Close the window to let it continue in the background.
- If tidying memory is canceled or stops partway, finished batches are kept and you can continue with the rest. It no longer times out while the model is still working, and sessions that do not fit in one run are left for the next.
- The details of a session show how much is remembered about its project, and open it from there.
- When an AI saves something to the project's memory, the chat shows it in one line. Click it to view the entry.
- When a project has more memories than the index holds, the rest are listed by name, so sessions still know they exist.
- The Memory page tells you when Antigravity cannot use memory yet, and asks before writing to its settings file.
- Every host keeps the memory of all your projects, so you can read and edit it from any of them, even while the host a project is on is offline. The same repository on different hosts shares memory by itself, and you can share or separate any projects, whatever their names and folders.
- Set a memory entry to apply to one host only, such as a local path or address. Other hosts list it without giving it to their AI programs.
- When two hosts change the same entry before they sync, the newer one is used and the other is kept, to view or restore on any host.
- Choose which AI programs use memory.
- The model used to tidy up memory shows which hosts it is available on, if not all of them.
- New command: `kuai memory`.
- Plugins can read and write project memory once you allow it. The new Remember plugin saves a message from a chat.
- Plugins can list your team's skills and MCP servers to search and add, give AI sessions background such as team guidelines when they start, and be told when a session starts, a project's memory changes or an MCP server requires sign-in. View the background with `kuai plugin context`.
- Android: View and edit project memory from the host page or a session's details, tidy it up and undo changes.
- Android: See the progress while memory is being tidied.
- Android: Install, update, turn on or off and delete skills from the host page, and read their files.
- Android: Add, edit and check MCP servers from the host page, sign in to them in the phone's browser, let Kuai manage ones already set up, and browse sources.
- Choose the AI program, model, thinking level and speed in one place, wherever Kuai asks: starting a session, in a chat, scheduled tasks, commit messages and tidying memory. Presets slide sideways when there are many, and each remembers what you last chose.
- Choose another AI program in a chat to hand the conversation over to it with the model you want.
- Commit messages and memory can be written with any preset, such as a second account, and with the thinking level you choose.
- Commit messages and memory tidy-up can also use Antigravity.
- Choose projects by workspace, and select or clear everything shown at once.
- AI programs, MCP servers and skills appear with their own logos and colors.
- Sessions in a run environment can no longer be opened in a directory that contains Kuai's own data, such as your home directory, because programs inside could reach it. Choose a subdirectory instead.
- On Linux hosts, sessions in run environments such as containers can use project memory and MCP servers that need keys or a sign-in. Your keys stay outside for servers reached by URL.
- Fixed a Claude Code chat still asking about folder trust, and never sending your first message, after you had declined, restarted and accepted.
- Fixed a Claude Code chat occasionally going blank for a few seconds while the host is busy.
- Fixed the web Git and Files pages switching to a different repository with the same name after you add or remove one, so staging or committing could go to the wrong place.
- Fixed renaming an MCP server on one host turning it back on for an AI program that another host had just turned off, when the two hosts were disconnected at the time.
- Searching the official MCP registry lists a publisher's own server first, and finds names typed with spaces.
- `kuai mcp check` exits with 1 when a server is not available. `kuai mcp add` reports options written after a URL instead of adding them as a command.
- Retry a step that failed after a scheduled task ran, such as opening a pull request, without running the task again. It continues in the same worktree and branch.
- A scheduled run you stop yourself, with End or Ctrl+C, is now shown as Stopped instead of failed. It is not retried and sends no failure notification.
- New commands: `kuai task stop` and `kuai task redo`.
- Fixed a scheduled command staying in progress forever after Ctrl+C on Linux hosts where the shell is `sh`, `dash` or `ash`.
- A one-time task now follows the "previous run still in progress" setting, so it no longer starts a second copy next to a run you started by hand.
- Comparing two versions of an Excel or SQLite file now says when the file has changed even though the cells shown are the same, for example when only a formula changed.
- Updating a plugin keeps the current version when the new one needs a program that is not on the host.
- An MCP server in the official registry that offers both a URL and a local package is listed once for each.
- Fixed a newly added repository not appearing under Selected projects while an MCP server or skill was open.
- Android: Stop a scheduled run from its page.
- Android: Unsent text, images and files in a chat are kept when the system closes Kuai in the background.
- Android: Fixed a new confirmation being shown as minutes old in notifications.
- Android: Fixed keyboards capitalizing or correcting addresses, commands and names as you type them.
- Usage and time in the title bar are now one button: usage bars and the time in your time zone. Click it to see the time and usage of every host, and the selected host's usage, network latency and speed, and top processes. Click your time zone to change it.
- New Overview page for each host: CPU, memory and network over the last 5 minutes, hour or day, the sessions using the most memory, every process with the session that started it, and listening ports. Search processes and ports, end a process, open a port in the browser, or put an idle session to sleep to free memory. Also available in the web app.
- New commands: `kuai system processes`, `kuai system ports` and `kuai system end`.
- Android: The host page shows how much memory and CPU each session uses. Tap one to open it, or put an idle one to sleep.
- Tabs and buttons in the title bar no longer overlap in narrow windows. Labels shrink to icons one step at a time.
- A scheduled task run now has a back button next to its title, and Back in the title bar returns to the task first.
- Session lists show when each AI session last finished working, next to its icon, with a blue dot for a reply you haven't seen. The bar and marks for new output from while you were away are gone.
- Each turn in a chat ends with the time it finished, stopped or failed. Hover over your own message to see when you sent it.
- Redesigned New Session page: Kuai's chopsticks hold the chosen repository, with recently used ones beside it. Click, drag, scroll or press the left and right arrow keys to switch, or click its name to search them all.
- New sessions start in the current directory or in a new worktree. Existing worktrees and worktree settings are no longer on this page.
- New worktrees copy ignored `.env` files by default.
- Notifications are now off by default, including on devices where they were on only because that was the default. Turn on "Notify when a session needs attention" in Settings to get them.
- The web app now uses the shared appearance, terminal, chat, shortcut, language and time zone settings instead of keeping its own in the browser.
- Starting Kuai at sign-in is now shared too: turning it on or off applies to all your computers.
- Changes reach your other hosts right away even while one host is offline or not responding.
- Fixed presets losing their order and default, and scheduled tasks losing their preset, after adding a host that already had its own.
- Fixed saved passwords being lost when a host was renamed because its name was already in use on another host.
- Fixed skills from private sources not being checked for updates, and kept skills no longer being updated after their source was removed.
- Fixed a memory entry kept to one host being overwritten or deleted by an entry with the same name on another host.
- Fixed opening a memory from a chat, and resuming sessions, going to another project after the AI moved into a repository inside the session's own, such as a submodule.
- Fixed Claude Code memories longer than 16 KB losing the rest when imported. Entries already cut short are completed from the original files.
- Fixed a memory Claude Code had just saved taking several seconds to appear, keeping its old date after an edit, and Claude Code repeatedly editing the index that Kuai maintains.
- Searching a project's memory lists every match instead of the first 20.
- Tidying memories now ends with a review of all of them: outdated ones are archived, overlapping ones merged and long ones shortened, after comparing them with the project's instructions, recent commits and files that no longer exist. One run covers all sessions, so there is no scope to choose.
- Long sessions are now read in full when tidying memories. Their middle used to be skipped.
- Memories written by tidying and by AI programs are much shorter.
- When the memory index is full, descriptions are shortened first, so it lists more memories.
- Sessions run by scheduled tasks are no longer counted or read when tidying memories. What you type in them still is.
- Fixed links to imported memories whose names contain dots or underscores.
- Android: Fixed a session's folder, branch and changes switching to another repository when the AI moved to a different directory.
- Fixed a check of an older MCP server (SSE) never finishing, and programs in the same directory losing their MCP servers when another session started.
- Fixed very small numbers in Excel files being previewed as 0, and comparisons of SQLite files missing recent changes.
- `kuai session new --chat … --wait` no longer loses the message when the program first asks whether to trust the folder.
- A command task whose output does not end with a line break now shows its last line in the run list.
- Fixed hosts syncing without a pause, and using CPU all the time, after you changed a host's code.
- Fixed the file editor overwriting another program's change when that change kept the file's length and modification time.
- Fixed the Linux app leaving behind an ended process each time it failed to connect to a host, which could use up the system's process limit after days of retrying.
- Fixed an error when saving a public address for this computer on its Connection page.
- Fixed setting names in the web app being squeezed into a thin column by long values in narrow windows.
- Scheduled tasks now continue by themselves when the host restarts in the middle of a run, for example to install Windows updates. A few minutes after startup, Kuai reopens the same AI session and asks it to finish. Steps that were already done are not repeated.
- Fixed a scheduled run cut off by a restart being shown as completed. When it cannot be continued, or the task is set to skip missed runs, it is now shown as Interrupted and you are notified.
- Fixed the host being allowed to sleep while an AI session waits for its own background work, such as a long render or build. Development servers left running do not keep it awake.
- The host proxy now also covers MCP servers, searches for skills and MCP servers, Kuai updates, web images in Markdown previews, and installing Claude Code on Windows.
- Changing or clearing the proxy now applies to plugins that are already running. A plugin with an open connection or file switches once it is closed.
- OpenCode now always uses the host proxy, including OpenCode opened outside Kuai, because its windows share one background service. The option to start it with `--standalone` is gone. If a session is working when you change the proxy, the service restarts after it finishes.
- Fixed OpenCode failing to open for a second account while the first one was in use.
- Fixed OpenCode sessions losing the MCP servers added in Kuai after OpenCode's background service restarted, for example after an update.
- Fixed skills in a Git repository that were never pushed, or that Git ignores, being listed for other hosts without ever reaching them. Those not pushed yet are marked Not pushed and reach the other hosts after you push.
- Choosing Other in a question now lets you type the answer right below it.
- Windows hosts delete the login key of a removed host on their own while another host is connected to them. Otherwise, the notice names the host whose key still needs administrator rights.
- Fixed "Can connect to other hosts" sometimes not taking effect when turned on while adding a host.
- An MCP server's page shows how it does on each host, such as a missing command or a sign-in that is still needed. Sign in on all hosts in one go.
- When an AI lists its steps, the chat shows the current step and how many are done above the message box. Click it to see all steps.
- Antigravity's thinking is now collapsed to one line. Click it to read the full text.
- Fixed Antigravity sessions still shown as working after they had stopped, for example when a background command or subagent had been canceled or stopped, or a development server was left running.
- Fixed approvals, questions, folder trust and `/` commands not working in chats with Antigravity 1.6.7, including in narrow windows and on phones.
- Fixed Antigravity sessions started with "Ask every time". `--settings` in the preset command was ignored, and commands still ran without asking if the global settings of Antigravity allowed it.
- Fixed messages with two or more images not being sent to Antigravity.
- Fixed changing Antigravity's permission mode in narrow windows, such as on phones. It failed and left a different mode on, and the chat could show a mode that was not in use.
- Fixed extra spaces shown inside long commands that Antigravity subagents ask to run.
- When Antigravity retries a failed request on its own, the chat no longer shows the turn as failed, and the error is removed once the retry succeeds.
- Fixed Antigravity sessions shown as idle, and completion notices sent too early, while steps were listed and a message was queued.
- Antigravity's questions also let you type your own answer right below them. In multiple-choice questions, it is sent along with the options you picked.
- Fixed an Antigravity subagent sometimes still shown as running after it was stopped.
- Fixed the working time including the previous turn when queued messages are handled one after another.

## 3.5.0

- Your hosts are now one shared list. Add, rename or remove a host anywhere and every host follows. Each computer shows itself as This computer; turning a host off and connecting at startup stay per computer.
- On a new computer, choose Join existing hosts and enter a join code from any host you already use. All your hosts, plugins, presets and settings arrive, with nothing to add again.
- Hosts sign in to each other with their own keys, so saved passwords are no longer needed between them. Removing a host removes its key everywhere.
- New switch for each host: Can connect to other hosts. It is off for hosts you add and on for computers you join yourself. A host with the switch off can ask, and you allow it from another host.
- Hosts with several addresses connect through whichever one works, and through another host when none does. Kuai checks the host key, so two networks using the same address no longer mix up.
- After reinstalling a computer and joining again, Replace another host… on its Connection page moves the old name and settings to it. Cloned systems get their own identity instead of being mistaken for the original.
- New commands: `kuai host invite`, `join`, `allow`, `deny`, `ask`, `leave`, `succeed` and `renew`.
- Kuai stops reconnecting to a host after several failed attempts, for example when it is turned off. Click the reconnect icon next to it in the host menu to try again. It also reconnects on its own once the network is back.
- Android: See and manage the shared host list, allow or remove hosts, and join with a code.
- Type `/btw` and a question in a Claude Code, Codex, OpenCode or Antigravity chat to ask something on the side. The answer appears in a card above the input box, without interrupting the current work or joining the conversation. Ask follow-ups, copy the answer, or, in Claude Code, hand it to a subtask.
- `kuai session send <chat> '/btw <question>' --wait` prints the answer to a side question.
- Subtasks you fork yourself in Claude Code now show above the input box while they run.
- Fixed Codex side conversations (`/side`) showing up as separate sessions, and chats refusing to send while one was open in the terminal.
- Fixed `kuai session capture --ansi` printing no colors.
- Typing `@` in a chat now lists every session instead of only the eight oldest, with the project name in front. Sessions in the same project come first, then the most recently active ones, and typing a project name finds its sessions.
- Sessions whose AI program is still running a command in the background now show the working icon in the session list, even after it has replied. Commands that only wait for connections, such as a development server, do not count.
- Fixed saved sign-ins (Git, GitHub CLI, Antigravity, network shares) being erased from Windows Credential Manager on a Windows host that restarted with no one signed in, when Kuai then connected to it over SSH.
- Fixed the saved Windows password of a host being lost when Kuai connected while the host was shutting down.
- Messages sent while Claude Code compacts the conversation stay listed as queued instead of disappearing until it finishes.
- Click an enlarged image to close it, like Esc; double-click to zoom.
- Images attached to the first message of a new chat now show as previews while the AI program is starting, instead of file paths.
- Choose your own time zone in Settings › General. Times across the app follow it, with host time added wherever the host is in a different time zone. It syncs between your computers like other settings.
- The title bar now shows your time and the host's time when the two time zones differ. Click it to see the dates and change your time zone.
- Scheduled tasks can run on your time zone instead of the host's, so "daily at 09:00" stays 09:00 for you through daylight saving changes on the host. New tasks use your time zone by default, and existing tasks keep running on host time.
- `kuai task add` and `kuai task set` accept `--tz` to choose the time zone of the schedule.
- Android: Choose your own time zone in Settings › Display. Tasks, runs and archived sessions show host time next to yours when the host is in a different time zone, and the host page shows both clocks.

## 3.4.0

- Every session now has a number like `dev2-t001`, shown in the title bar next to the branch. Click it to copy.
- Sessions can message each other, on the same host or across hosts. Type `@` in a chat to pick a session, or let the AI use `kuai session send <number> '…' --reply`. The reply comes back to the chat on its own.
- Messages from other sessions show as cards naming the session they came from; click the number to open that session. Replies still on their way are listed above the input box.
- Messages work in both directions even when only one of the two hosts can connect to the other, and can pass through a third host.
- Set each host's code under Manage This Host > Session Messaging, or with `kuai host code`. Hosts without one get four random letters.
- `kuai session` commands accept a session number directly, without `--host`.
- Android: See a session's number under its title; touch and hold it to copy.
- The New session page now opens in the view set as the default for AI sessions. Switching between Chat and Terminal on the page applies only to that session.
- Fixed Codex chats showing the terminal and not sending messages when the thinking effort is Ultra.
- Fixed messages from a chat sometimes failing to send when the input box in the terminal already contained unsent text.
- Fixed questions that Codex asks while it keeps working disappearing from the chat after a few seconds.
- On Windows, closing or archiving a session also ends the background commands its AI program started through Git Bash. Sessions opened before this update need to be reopened first.
- On Windows, AI sessions with a background command still running, such as a development server, no longer go to sleep automatically.
- On Linux, closing or archiving a session also ends the background commands its AI program left running with `nohup` or `&`. Commands you typed yourself keep running. Sessions opened before this update need to be reopened first.
- Sessions whose subtasks are still running now show the working icon in the session list, even after the main chat has replied.
- Fixed the local host, and other hosts, staying disconnected after another computer updated Kuai's background process to a newer version than the open window.
- Fixed port forwards staying open, with no way to stop them, after Kuai's background process crashed or was killed.
- Fixed plugin pages that were closed before they finished opening continuing to refresh in the background.
- Fixed images you had viewed on the desktop staying in memory until Kuai was restarted.
- Web: Fixed memory use growing each time you switched between sessions or repositories.

## 3.3.0

- Kuai now supports Traditional Chinese, Japanese, Korean, Spanish, French and German on desktop, Android and the web.
- Android: When Kuai doesn't support the system language, host and session messages now use English consistently.
- Kuai now writes application logs and diagnostic reports in English, regardless of your interface language.
- Choose an option directly in chat when Claude Code shows a menu above the prompt.
- Copy a code block using the button in its upper-right corner.
- New chats open in the chat view right away with your first message already shown, instead of showing the terminal first.
- AI sessions now open in the chat view by default. If you prefer the terminal, choose it again in Settings.
- When a program shows a dialog that Kuai doesn't recognize, chats display that part of the terminal with keys to respond. If the dialog blocks your message, the message stays in the input box.
- Returning to a chat shows its previous content immediately while the latest messages sync.
- Fixed a trust prompt briefly appearing in the terminal before moving to the chat when starting Antigravity in a new directory.
- Uninstall a plugin directly from its page: right-click its title bar tab, or use the new More button in the page's upper-right corner.
- Remote hosts now show an operating system logo and how they connect (SSH, VNC, FTP and so on). Kuai detects the system the next time you connect over SSH; you can also choose it in the host's details.
- Filter remote hosts by connection type, or search them by operating system.
- Android: The Remote page shows each host's operating system logo and connection type.
- Installed plugins can be searched and filtered by category, and each one shows its icon and category.
- Change the model, thinking effort or permission mode in a chat while the program is working. The change applies from the next request.
- Switch Codex between Standard and Fast speed in a chat, including while it is working. Codex also uses the new speed for new sessions.
- Fixed Claude Code usage failing to update when the computer is busy. Reading it no longer scans the whole session history.
- When usage can't be read, the reason now matches the actual cause and follows the interface language.
- In chats, the steps of the latest turn stay expanded until you send your next message, including while the program continues on its own after a background task.
- Connect to Windows Remote Desktop from the Remote page with the new RDP plugin in the plugin library.
- Web: Fixed a tooltip covering the toolbar of VNC and other plugin pages.
- The plugin library shows screenshots of what each plugin does. Switch between cards and a list at any time.
- Select several plugins and install or enable them together. A single confirmation lists what each one can do. `kuai plugin add` and `kuai plugin enable` also accept several plugins.
- Markdown and Word files show an outline on the right. Click a heading to jump to it.
- View PDF files with an outline, thumbnails, search, zoom and rotation. On Linux desktops they open in the browser.
- Rotate images while viewing them, and save JPEG, PNG and BMP files the new way up without losing quality. `kuai fs rotate` does the same.
- Zoom and drag images in place on the Files page.
- Excel files now keep their colors, number formats, merged cells, column widths and frozen panes. Select cells to see their sum, average and count.
- Word files now keep their layout, pictures, colors and tables. On Linux desktops they are still shown as plain text.
- Android: View PDF files, rotate and save images, jump between headings with an outline, and see Excel and Word files the way they look on a computer.
- Android: Fixed photos appearing sideways when the camera was held upright.
- Fixed the running indicator staying still when Kuai was started while Windows animation effects were off, for example over Remote Desktop.
- A chat that stops at its usage limit continues by itself after the reset. Turn it off in that chat, or for the whole host under Manage this host > AI programs.
- Fixed scheduled tasks ending as idle while the AI was waiting for a long background command, such as a render. The idle time now counts from when the last command or subtask finishes.
- Fixed scheduled Codex tasks ending after 10 minutes while Codex was still working.

## 3.2.0

- Redesigned the chat sidebar. It lists the host, directory, branch, instructions, and memory at the top, followed by MCP servers and changes. A shortcut next to Changes opens the commit view.
- View and edit instructions (`CLAUDE.md`, `AGENTS.md`, and others) in the sidebar, grouped by This Project, Only Me, and All Projects. You can also view, edit, and delete Claude Code memories.
- View the MCP servers connected to the session in the sidebar. For Claude Code, you can see tool counts and reconnect to servers.
- Chats now display bars and panels rendered by Claude Code mods. Bars appear above the input box, and panels appear as sidebar tabs.
- Click the context usage indicator in the lower-right corner of the input box to see a breakdown for Claude Code.
- Enter `/resume` in a chat (`/sessions` for OpenCode) to open Restore session. Search by title, directory, or branch, then preview and resume a session. The command isn't sent to the program.
- All Commits now shows the commit list above the details. Drag the divider to resize the panes or move it all the way up or down to fill the view with one pane. You can also click Expand or Collapse.
- Commit details now have three tabs: Commit, Changes, and All Files. Changes keeps the file list visible on the left, shows file counts and added and deleted line counts for each directory, and selects the corresponding file as you scroll through the diff. Browsing stays responsive even for commits that change thousands of files.
- Stop the daemon from Manage Host → Daemon or with `kuai daemon stop`. Stopping it ends all sessions and prevents it from running automatically until you start it again. Restarting the daemon keeps sessions active.
- Windows: The daemon has a notification area icon that shows the session count and sessions awaiting confirmation without opening Kuai. Use it to open Kuai or the web app, or to restart or stop the daemon. Hide it from the Daemon page.
- Turn off scheduled usage checks or set their interval in Manage Host → AI Programs → Quota or with `kuai quota`. The interval increases automatically after consecutive failures.
- Set a display name for this computer under Settings → Phone. It appears on phones, in the web app, in notifications, and on other hosts. It defaults to the system's computer name.
- Send messages, images, and files in a subtask's chat, stop that subtask on its own, or respond when the program asks for confirmation (Claude Code and OpenCode).
- Answer Codex questions in the chat while it works. Answer only some questions or come back to them later, and keep sending messages in the meantime.
- When you assign more work to a completed subtask, the list shows the new assignment and restarts the elapsed time and step count.
- When Codex thinking contains only subheadings, the chat combines them into one line. Click to see them all.
- Fixed missing context usage in Claude Code chats.
- Fixed an active program occasionally appearing idle for a moment and resetting its timer.
- Fixed the sidebar continuing to show a session's worktree after it was deleted.
- Fixed the "Action Required" prefix appearing in the session name while Codex was waiting for an answer.
- Fixed messages sent from the chat going to a Claude Code subtask that was open in the terminal.
- Fixed some web app requests on Windows occasionally never receiving a response.
- Fixed search queries and typed text going to the main chat when viewing a subtask in the web app.
- Fixed certain lengths of messages with images failing to send with a "Could not confirm that the content was entered" error.
- Fixed some chats failing to start with a "Terminal session with this name already exists" error when multiple chats were created at once in the same directory.
- Fixed slow-starting MCP servers being mistaken for running commands, which prevented sessions from hibernating and delayed the end of scheduled tasks.
- Change the address your phone uses to connect to this computer at any point while adding it. If the jump host connection fails, Kuai waits up to 12 seconds and shows which address to use instead.
- Fixed automatic address selection for phone connections choosing a proxy or virtual machine's network adapter, or mistaking another computer with the same address on the jump host's side for this computer.
- Fixed the verification code reappearing after you approve adding a phone.
- Fixed automatic route selection falsely reporting a successful direct connection when this computer used a proxy's virtual network adapter (TUN), causing it to skip trying other hosts.
- Android: Take photos and send files in chats and when starting a session. You can also take and send photos from the terminal.
- Android: The chat input box now gives text its own row, with model, mode, and other buttons below to prevent accidental taps while typing.
- Android: The host list shows each host's OS logo and highlights the current host with color. The home screen also shows the logo next to the host name.
- Android: The host list no longer shows disabled hosts.
- Android: Notifications now use the new logo.
- Android: The top bar shows longer titles on narrow phones.
- Android: Fixed unsent text disappearing when switching between chat and terminal or after reconnecting.
- Android: Fixed notification taps failing to open the corresponding session while a system dialog, photo picker, or camera was open.

## 3.1.0

### Interface

- Introduced a new logo: two chopsticks form a K. The icon is consistent across all three clients.
- Added an accent color to highlight selected sessions, tabs, options, and primary buttons. AI program icons and quota rings use each program's own colors.
- Zoom in the full-size image viewer with the scroll wheel, a two-finger gesture, or the `+` and `-` keys. Drag to pan and click to toggle between fit-to-window and original size. You can also open full-size images from the Files page.
- Changes, Provider, and Sessions in This Repository are now collapsible in the session sidebar.

### Sessions and chat

- Simplified the chat layout. Thinking appears inline as chat text, and consecutive steps are grouped into one line. Individual steps show what they do. Expand a step to see the exact command and how long it took.
- Background subtasks appear above the input box. Click one to open its live chat (Claude Code, Codex, OpenCode, and Antigravity CLI).
- Messages sent while the program is working show Send Now below them. Click it to send without waiting for the current step to finish. The running command continues in the background. Codex handles messages immediately and doesn't show this button.
- Images and files from Claude Code appear directly in the chat. Click an image to enlarge it or a file to open it.
- Results from background commands and subtasks appear in the step that launched them, without taking up a separate line.
- Filter repositories by workspace when starting a session. Starting from a repository automatically selects its workspace.
- The model list opens immediately and refreshes stale entries in the background.
- Switch between chat and terminal while a scheduled task is running, including in sessions opened with Continue conversation.
- Removed Antigravity CLI prefixes from session names. The first message serves as the title until Antigravity CLI sets one.
- File references in Codex replies appear as links.

### Quotas

- Click the quota ring to see the current session's account first. All Accounts lists the others. Antigravity CLI quotas are grouped by model.
- See extra usage for Codex and Claude Code, along with reset card counts and expiration dates. Redeem Codex reset cards directly or with `kuai quota reset`.

### AI programs and presets

- pi is built in. Start a chat, pick a model, or continue your last chat without installing a plugin.
- Qwen Code, CodeBuddy, Kimi Code CLI, and GitHub Copilot CLI are now available as optional plugins in the plugin library (`qwen-agent`, `codebuddy-agent`, `kimi-agent`, and `copilot-agent`). Update `codebuddy-agent` if it's already installed.
- Presets added on other hosts sync but are hidden from menus by default. Turn on Show on the Presets page to use them.

### Android

- Android: Scrolling up in a chat reveals Previous Message at the top and a jump-to-bottom button at the bottom.
- Android: Moved Files and URLs from the session's top bar to the "⋯" menu so longer titles fit.

### Fixes

- Fixed messages sometimes failing to send in small windows, on busy computers, or when they contained emoji.
- Fixed some Codex sessions showing a "Could not recognize the program's interface" error and blocking messages from being sent.
- Fixed chats sometimes disappearing without explanation when an AI program exited immediately after launch.
- Fixed AI programs provided by plugins failing to start when you selected Continue Last Chat.
- Fixed chat history occasionally taking longer to appear when continuing a Claude Code chat.
- Fixed Claude Code chats showing "No response requested." and Antigravity CLI chats showing prompts that plugins sent to the model.
- Fixed running scheduled tasks and tasks awaiting confirmation showing the elapsed time from when they last stopped.
- Fixed the update indicator in the title bar pushing the Close button out of narrow windows.
- Windows: Fixed the taskbar and Start menu still showing the old icon after an update.
- Linux: Fixed the old icon persisting after switching from the portable version to the .deb package.
- Linux hosts: Fixed model and permission mode selection sometimes being unavailable in newly launched AI programs on busy hosts.
- Web: Fixed files sometimes failing to open on Windows hosts after the page sat idle for more than a minute, and long directory paths overflowing the sidebar.

## 3.0.0

### Interface

- Redesigned the desktop, web, and Android apps with a neutral gray palette that reserves color for items awaiting action, failures, and new replies. Lists and content sit side by side without borders or dividers.
- The title bar shows host CPU and memory usage, and a ring at the bottom of the left pane shows AI usage. All running states use the chopstick animation.
- Settings are searchable, and Reminders and AI Sessions have their own pages. The command palette search box moved to the top.

### Plugins

- Added a plugin library under Manage This Host › Plugins. Find plugins by type or name, read descriptions and changelogs, and install or update plugins directly.
- The built-in official plugin source includes plugins for Docker, KeePassXC, 1Password, Tailscale, VNC, FTP, SQLite, and more. Add any Git repository as a plugin source.
- Plugins can add title bar pages, session details panels, menu items throughout the app, commands in the "/" menu, clickable links, "@" suggestions, file previews, notification channels, and more. See `plugins/README.md` for developer documentation. The development package is MIT-licensed.
- Before enabling a plugin, see what it will connect to, run, read, or write. While running, plugins can ask for input and show progress, and you can cancel them. Each plugin has a log you can view.
- Built-in plugins provide GitHub and GitLab integration, web link copying, ticket and commit ID recognition, `@` references to commits and branches, committing and creating merge requests, prompts, archives, Jupyter notebooks, and WSL hosts. They require no installation and can be disabled.
- The `http-api` plugin exposes session status through an HTTP API on this computer for lights, buttons, and scripts.

### Sessions and chat

- Chats support Antigravity CLI, plus CodeBuddy Code and pi through the `codebuddy-agent` and `pi-agent` plugins.
- Added Search Chats to find any Claude Code, Codex, or OpenCode chat on the host and continue it. Press Ctrl+F to search within a chat.
- Answer program questions, approve plans, and select options from menus such as `/model` and `/effort` directly in the chat. You can view and respond to the full prompt even when it's taller than the screen or the terminal window is very small.
- Approval cards show the full command, changes, arguments, working directory, and any risk warnings from the program. Options like Don't Ask Again show what they authorize.
- Images and screenshots the program reads or generates appear directly in the chat. Go to the previous or next image in the full-size viewer.
- Each program's Thinking section shows a preview. Click to read the full text. Claude Code's comments between steps appear directly in the chat.
- Chats show queued messages, images attached to messages sent while the program is working, commands run with `!`, and automatic retry reasons and counts. Elapsed time is shown in minutes, hours, and days.
- Added Hand off and Export Chat to the session menu. Export to Markdown or a plugin-provided format, including for hibernated and archived sessions.
- Choose a runtime environment for sessions, presets, and scheduled tasks, such as a Docker container through the `docker-runner` plugin.
- Hibernated sessions resume faster. If a session fails to start or resume, Kuai explains why and lets you restart or resend.
- Unsent text and attachments are preserved when switching sessions or quitting. The host tracks which sessions you've viewed, so viewing one client clears its alert on the others.
- Session details identify the plugin that provides each feature. Use Change Provider if Kuai can't recognize the program's interface.
- Claude Code chats start in Full Access unless you select another permission mode. Preset commands honor the mode specified in the command. Chats started in Plan mode ask before editing files or running commands.

### Hosts

- Added Overview to Manage This Host, with system, CPU, memory, disk, network, GPU, and process information.
- Renamed the SSH page to Remote. With plugins, you can connect to Telnet, FTP, VNC, and Docker containers, and automatically list Tailscale hosts.
- Use WSL distributions or Docker containers as hosts without an SSH server. Docker containers use the `docker-reach` plugin.
- Retrieve passwords and private key passphrases from KeePassXC or 1Password through the `keepassxc` and `onepassword` plugins without storing them in Kuai. Credentials saved in Kuai can be viewed and copied in the interface.
- Added Notifications to Manage This Host. Send notifications through webhooks (Slack, Feishu, WeCom, and DingTalk) or Telegram, even when Kuai is closed.
- Transfers are compressed for faster first connections to hosts and faster updates to Kuai on those hosts.
- Port forwarding resumes automatically after a disconnect. If an automatically selected port is in use, Kuai retries with another port.

### Sync

- Plugins, presets, notification channels, and Git hosting platforms sync automatically across hosts, just like hosts listed on the Remote page. Appearance, terminal settings, and keyboard shortcuts sync across computers.
- Added Manage This Host › Sync, which lists sync status by category, hosts, and recent changes. Turn off sync by category or host, or view and toggle it from the upper-right corner of the corresponding pages.
- Kuai warns that uninstalling a plugin or deleting a preset also removes it from other hosts. Computers with different existing interface settings keep their own settings until you choose which computer's settings to use on the Sync page.

### Git and files

- The Git page shows pull or merge requests and checks for branches and commits, and lets you create requests on GitHub and GitLab. Git hosting platforms moved from Settings to Manage This Host.
- The commit dialog can draft commit messages with Claude Code, Codex, or OpenCode.
- See which commits would be lost before switching away from a commit that has no branch or force-deleting a branch.
- On the Files page, expand archives as folders and preview web page files, Word, Excel, PowerPoint, CSV, Jupyter notebooks, and SQLite through the `sqlite` plugin. Kuai explains when a preview is unavailable.
- Diffs compare tables cell by cell and compare Word documents and notebooks as converted text.
- Click a file or directory outside the repository in a session to open it on the Files page.

### Scheduled tasks

- Tasks can run commands and check URLs. Add steps before or after a run, such as creating a worktree or committing and creating a merge request.
- Configure automatic replies, how long to wait for an answer, what to do when quota runs out, and when to retry after failures.
- Add triggers that run tasks when a file changes or an HTTP request arrives. HTTP triggers use the `http-trigger` plugin.
- Each run shows the results and output of every step and can be canceled. After it ends, view, search, or export the full chat.

### Other changes

- Kuai prompts before closing when settings, tasks, hosts, or presets have unsaved changes. Closing the web app's Files page or a file transfer also prompts for confirmation.
- Terminal: Open full paths and URLs that wrap inside tables or borders. Paths with line ranges such as `a.rs:128-140` are supported.
- Added CLI commands including `system`, `forge`, `oneshot`, `plugin`, `session search|restart|export`, `task export`, `archive export`, `repo message`, and `ssh file`. See `kuai help`. `session new --preset` accepts an initial message, and `sync` replaces `ssh sync`.
- Android: Redesigned the interface to match the desktop app.
- Android: Added a Plugins tab to the home screen for installing plugins and opening their pages and panels.
- Android: Search all chats, view merge requests and checks, see results for each task step, and add or edit hosts on the Remote page.
- Android: Enter a password and verify the host key when reconnecting to a host.
- Android: Added ← and → to the terminal key bar. Partially entered text is preserved when switching between light and dark mode, changing the font size, or leaving and returning.
- Android: Fixed terminal scrolling in full-screen programs, including full-screen Claude Code, OpenCode, and `less`.
- Android: Fixed missing notifications when locking the screen or switching apps with a session open, duplicate notifications after reconnecting, and the notification's Allow action sometimes applying to a later request.
- Android: Fixed quota loading getting stuck, text being lost when a message failed to send, and accidental taps on confirmation cards as they appeared.

### Fixes

### Security

- Saved passwords are no longer sent to jump hosts in `~/.ssh/config`. To log in automatically, add the jump host in Kuai.
- Fixed passwords syncing back from other hosts after you removed a host from Remote using the web app or CLI.
- Fixed background sync repeatedly trying to log in to hosts that had rejected the login.

### Data loss fixes

- Fixed worktree deletion on Windows clearing directories targeted by directory junctions inside the worktree, such as a shared `node_modules`.
- Fixed file discard, restore, and hard reset operations deleting files inside directories or directory junctions that occupied the target path.
- Fixed new files or commits on no branch being lost when a worktree was automatically deleted after a session ended.
- Fixed renaming the latest stash deleting a different stash. On Windows, fixed untracked files disappearing from the working tree when Stash and Switch failed because a file was in use.
- Fixed executable permissions being lost and symbolic links being replaced when uploads overwrite files or files edited on this computer are transferred back. Also fixed incomplete symbolic link contents in folders.
- Fixed host, preset, scheduled task, and other settings sometimes being lost after a power outage or system crash.
- Fixed other devices' public keys sometimes being lost on the host when the connection dropped while adding a phone.

### Sessions and chat

- Fixed send failures for messages containing emoji, Thai, or Hindi, messages ending in `@file`, `$skill`, or a backslash, and long messages in narrow windows. Fixed messages starting with "!" being run as commands.
- Fixed image attachments being sent to Claude Code, Codex, and OpenCode as file paths only.
- Fixed an outgoing message or the first message in a chat accidentally selecting an option in a newly opened confirmation dialog, including the option to trust the working directory.
- Fixed chat messages failing to send when Find, Full History, `/diff`, or a similar terminal view was open, or when text remained in the input box.
- Fixed the first message in a new session being delayed, dropped, or sent twice when the program had an animated splash screen or the computer was busy.
- Fixed updates to Kuai losing outgoing messages or answers, or reporting them as unsent after they had been sent.
- Fixed sessions resumed from hibernation or archives failing to reuse their original account and permission mode, and briefly appearing as terminal sessions.
- Fixed the selected permission mode and the scheduled task's When Confirmation Is Required setting being ignored when a preset command was configured to skip confirmation.
- Fixed a false “Stopped” message when a program kept running after clicking “Stop,” and sessions staying in “Waiting for Confirmation” after you responded in another app.
- Fixed missed reply notifications and missing confirmation indicators for AI programs without hooks. Fixed detection of AI programs running in Git Bash with newer versions of Node.js.
- Fixed new files created by Claude Code showing “+0 −0,” unfinished subagents disappearing from chat when others finished first, and open sessions losing their chat view after an automatic update.
- Fixed missing approval, MCP tool, and form cards in Codex chats, failed turns showing as completed starting with Codex 0.179, and separate Codex sessions in the same directory appearing as one chat.
- Fixed OpenCode subagent approvals, different sessions showing the same status, `/` commands and `$` skills not working, presets for different accounts connecting to the same service, and sessions opened in new worktrees still running in the original directory.
- Fixed quota, model, and sign-in checks repeatedly starting and stopping MCP services, which disconnected MCP in other sessions.
- Fixed closing, archiving, or putting sessions to sleep on Windows hosts stopping background services that other sessions were still using.

### Terminals and hosts

- Fixed the session list sometimes staying empty after updating and reopening Kuai until you created a new session.
- Fixed all terminals closing on Windows after a failed update or an unexpected daemon exit. Terminals now reconnect automatically and retain their display.
- Fixed all terminals freezing on Windows when accessing a disconnected network drive.
- Fixed terminals connected through another host continuing to scroll long after pressing Ctrl+C during heavy output.
- Fixed misaligned lines when returning to a full-screen Claude Code session or opening it on another device. Terminal width now resets after viewing it on a phone.
- Fixed password-based host sign-in when the username or installation path contained Chinese characters. Fixed trying only the first address for a hostname and connecting to the wrong target when a container shared its host’s home directory.
- Fixed a possible failure to connect to this computer on first launch after installing or upgrading on Linux.
- Closing a terminal from the remote page while its host is disconnected now stops it instead of only removing it from the list.
- Terminal links now become clickable as soon as you press Ctrl.
- Fixed messages still appearing in Chinese and button labels and names getting cut off in the English UI.

### Git and files

- Fixed “Rebase Paused” persisting after conflicts were resolved and lines starting with “#” disappearing from commit messages when continuing a rebase.
- Fixed Git settings such as `diff.submodule` and `GIT_SEQUENCE_EDITOR` causing missing submodule changes, incomplete patch exports, and commit reorganization not taking effect.
- Fixed discard and stash failures on Windows when many files were selected, and reduced memory use when viewing very large commits.
- Fixed Git operations staying in progress after a hook started a background process.
- Fixed “Commit and Create Merge Request” pushing directly to the remote’s default branch after that branch was renamed.
- Fixed worktrees with fetched submodules failing to delete and changes going undetected after a repository directory was deleted and recreated at the same path.
- Fixed files whose names differ only by case overwriting each other when transferring folders from Linux to Windows.

### Scheduled tasks

- Fixed runs being missed if the host restarted or was updated while the run was starting, and steps longer than 10 minutes being interrupted and rerun when no client was connected.
- Fixed runs waiting after the quota reset, canceled runs still starting, and occasional failures to clean up worktrees or send notifications after completion.
- Fixed “File Changed” tasks triggering themselves repeatedly and missing some triggers that arrived in quick succession.
- Fixed failed task commands on Windows always returning exit code 1 and times being off by one hour on hosts in time zones that observe daylight saving time.
- Fixed “Continue conversation” for tasks that ended after a Kuai update and for task sessions that had gone to sleep.

### Web and command line

- Fixed the web client disconnecting after 75 seconds of inactivity on Windows hosts, copying failing over HTTP, and drag-and-drop folder uploads sometimes missing files without warning.
- Fixed `kuai session send --wait` and `kuai task run --wait` returning early or returning the previous result.
- Fixed password entry and Ctrl+] to disconnect in `kuai ssh connect --attach`.
- Fixed errors when piping CLI output to commands such as `head` or passing text that starts with “-”.
- Fixed a startup crash when the data directory was not writable.

## 2.24.1

- Security fix: Kuai now validates IDs supplied by the peer when syncing SSH hosts and keys. A compromised server could previously read and write files on computers that synced with it. Update all hosts as soon as possible.
- Security fix: Hosts with sync disabled can no longer re-enable it on their own. Previously, they could resume sync through another host or by changing their ID, then receive SSH passwords and keys again.
- Added update channels under Settings → About. Choose Preview to get new features early. Stable is the default, including on phones.

## 2.24.0

- Unified AI sessions. Chat is another view of the native program running in the terminal. Use the session header button to switch views. Desktop and web default to the terminal, and phones default to chat. You can change the default in Settings.
- Chat reads the program’s own saved history. Activity appears step by step, and you can inspect subtask steps and the images and screenshots the program reads.
- Confirmation prompts and option menus appear as cards in chat. Changes to the model, reasoning effort, and permission mode apply only to the current session.
- Chat supports Claude Code, Codex, and OpenCode. Antigravity CLI, Qwen Code, Kimi Code CLI, and GitHub Copilot CLI are now terminal-only. Removed “ACP Command” from presets.
- After upgrading, existing chat sessions become sleeping terminal sessions or archived sessions. You can resume them as usual.
- Removed automatic resumption after usage resets, automatic compaction thresholds, prompts to compact before resuming long chats, “Retry” and “Compact Chat” after errors, queued-message recall, and force quit (now handled in the terminal).
- “Hand off” now starts a new session that reads the original chat history and picks up where it left off. The original session is preserved.
- Added plugins. Under Manage This Host › Plugins, install from a directory or Git URL, then confirm to enable the plugin. Choose which plugin provides each program on the AI Programs page. See `agents/README.md` for authoring instructions.
- Install the repository’s `agents/pi` and `agents/codebuddy` plugins to use pi and CodeBuddy Code in chat view.
- Added a built-in CodeBuddy Code preset. You can select a model and permission mode in Qwen Code and CodeBuddy Code terminals.
- CLI: Added `kuai plugin`, `kuai notify` (send notifications via Webhook or Telegram when a session awaits confirmation or a scheduled task fails to run), `kuai fs preview` (convert Word, Excel, and PowerPoint files to text), and `kuai session export` (export chats).
- Scheduled tasks can now run when files change or new commits appear on the remote: `kuai task add --on file|git`.
- Android: Dark mode is now the default.
- Fixed web sign-in links opening without signing you in.

## 2.23.0

- Web: Matched the desktop app across the management, Git, Files, and SSH pages, including menu, dialog, and notification sizes.
- Web: Reopening the page highlights sessions that made progress while you were away. Session rows can show the last line of output. Set the font and font size for the interface and chat view.
- Web: Added a keyboard shortcut settings page. Back and Forward now navigate only within Kuai.
- Web: The host menu shows each host’s connection status. Restored “Remove Host” in “Manage This Host.”
- Web: View output and cancel fetch, pull, push, and stash operations on the Git page. The sidebar, local changes, and commit list are fully keyboard-accessible.
- Web: Each path segment on the Files page is clickable. The file tree supports keyboard navigation and a context menu. Open web page files in the browser.
- Web: SSH terminals show jump hosts and connection progress. You can cancel while connecting. Ctrl+click a local address to copy it and see a port forwarding prompt.
- Web: Fixed a blank page when adding or editing an SSH host in 2.22.0.

## 2.22.0

- Web: Redesigned the interface to look like the desktop app when viewed in full screen.
- Web: Scheduled tasks now use cards and detail pages. The two-column edit dialog lets you choose a worktree, enter a model manually, and trust the directory.
- Web: Terminals show connection, disconnection, and exit states. Press Enter to reconnect or restart. Click links, drag or paste files to upload them, and use Ctrl+Plus or Ctrl+Minus to adjust the font size. Scroll back to see message markers and a jump-to-bottom button.
- Web: View sessions side by side and press F6 to switch between the sidebar and the terminal.
- Web: Start sessions in a new or existing worktree. When a session ends, Kuai asks whether to delete the worktree.
- Web: Added terminal settings for line height, cursor, scrollback lines, copy on select, right-click behavior, and passing Ctrl+V to the program.
- Web: Dark mode is now the default. The title bar prompts you to refresh after Kuai is upgraded on the host.
- Web: Fixed “Stage All” doing nothing when no filter was applied.
- Web: Automatic reloads on the Files page no longer overwrite what you’re typing.
- AI sessions awaiting confirmation can’t be put to sleep. Kuai explains why.
- Changing the interface language now also changes the language of messages from all hosts.
- Android: Grouped the items in the session menu.
- Fixed a crash on launch in Android 2.21.0. That version can’t update automatically, so install this release manually.
- Fixed Kuai being removed when an upgrade failed to install on Windows.

## 2.21.0

- Reorganized the session context menu and added “Sleep.” It immediately stops the AI program and frees memory, then resumes the session when you type again. It’s also available in the “⋯” menu on web and phones.
- CLI: Added `kuai session sleep`.
- Sessions resumed from the archive keep their original names.
- Web: Added “Manage This Host” to manage repositories and workspaces, presets, AI programs, the daemon, web access, connections, and phones. You can also add hosts there.
- Web: Added Git comparisons, file history, line-by-line blame, commit recovery, commit reorganization, a merge editor, patches, image comparison, an activity log, an overview of worktrees and subrepositories, and custom commands.
- Web: Commit search updates as you type. Commit details show all changes and files. In diffs, you can search, ignore whitespace, or show the entire file.
- Web: View local changes in a flat list or by directory. Add review notes to changed lines and insert them into a session.
- Web: See what will happen before merging, rebasing, resetting, or force pushing. Drag branches to merge them, select multiple sidebar items for batch operations, fetch automatically, and view operation output.
- Web: The SSH page adds a terminal details panel, sync settings, import and export, and side-by-side viewing and simultaneous input for multiple selected terminals. In the file pane, select another computer, edit files in the browser, or drag files to the terminal to upload them.
- Web: Added the command palette (Ctrl+P) and the option to open hosts in new windows. Aligned the interface with the desktop app.
- Web: When you connect through a reverse proxy without an external address configured, Kuai explains how to set one.

## 2.20.0

- Web: Added a Files page to browse, edit, and save repository files, preview Markdown and images, and upload and download files.
- Web: Added an SSH page to manage hosts and groups, open terminals, transfer files between two panes, and configure port forwarding, quick commands, and keys.
- Web: Click a file path in chat to open it on the Files page at the specified line.
- Android: Open files and host-local URLs from a session, and browse the session directory.
- Sleeping terminals show chat history only for full-screen programs, such as Claude Code in full-screen mode. Codex and similar programs still show the terminal.
- When full-screen Claude Code is put to sleep or archived, chat history also appears in side-by-side view, on the Archived page, and on phones and the web.
- Full-screen Claude Code keeps its permission mode when resumed from sleep.
- Archived AI terminals now show the last reply in place of the status bar.
- “Resume” on an archived terminal uses the preset that opened it, so programs with multiple accounts no longer switch to the wrong one.
- SSH: Removed the default key. Hosts without a selected key now use SSH’s normal authentication behavior. Installing a public key on a host selects that key for the host.

## 2.19.0

- Web: Added a Git page for staging, committing, pushing, pulling, viewing commit history, managing branches and tags, stashing, and resolving conflicts.
- Presets can specify a program and configuration directory. Wrapper scripts and aliases now support opening chats, selecting models, and checking quota. Use a separate preset for each account in the same program.
- Built-in presets are always listed across all hosts and can only be enabled or disabled. Modified built-in presets become custom presets.
- The AI Programs page shows the signed-in account and lists each additional configuration directory on its own row.
- Android: The home header shows subscription quota. Tap it to see all tiers and reset times for each subscription.
- Update the Android app as well. Older versions show built-in presets without names when connected to a newer host.
- Scheduled tasks: Claude Code is no longer stopped as idle after a background task wakes it and it resumes work.

## 2.18.0

- Web: Run `kuai web enable` on the host, then open Kuai in a browser and sign in with the host account password. View and manage sessions, terminals, chats, archives, and scheduled tasks.
- Manage This Host: Added “Web” to toggle web access, manage signed-in browsers, and open Kuai in a browser.
- Sleeping Claude Code and Codex terminals show scrollable chat history on the desktop Sessions page and on Android.
- Switching back to a host restores the page and session you had open.
- Scheduled tasks: “Continue conversation” resumes the chat within that run and keeps it off the session list. Use “Convert to Regular Session” to move it there.
- Android: Send images and files from the terminal using the paperclip to the left of the input box. Kuai uploads them to the host and pastes their paths into the terminal.
- Android: Large images sent in chat no longer appear sideways. HEIC and similar formats are automatically converted to JPEG.
- Android: “Continue conversation” from a task stays on the run page. Back returns to the task.

## 2.17.0

- SSH: Hosts, groups, passwords, keys, port forwarding, and quick commands sync automatically across your hosts.
- SSH: If a direct connection fails, Kuai automatically connects through your other hosts. It remembers working routes, which you can pin.
- SSH: Kuai stores and syncs keys. Import keys from `~/.ssh` on each host with one click.
- SSH: Import from 9 programs, including Xshell, PuTTY, and SecureCRT, or from CSV and Kuai files. Export to Kuai files, OpenSSH configuration, or CSV.
- SSH files: Select any host in the left pane. Transfer files directly between two hosts behind the same jump host.
- Needs Attention lists only sessions awaiting confirmation or a response, or sessions that encountered an error. Sessions with completed replies show a bold name, a dot, and a timestamp.
- Notifications include the last paragraph of the AI’s reply.
- New terminals send the first message automatically without waiting for you to press Enter.
- Terminal: A terminal viewed on a phone returns to its desktop width as soon as you leave. Previously wrapped file paths remain clickable after resizing.
- Terminal: Qwen Code, Kimi, and other AI programs also keep the host awake while working.
- Terminal: Claude Code appears in Needs Attention as soon as it stops with an error.
- Chat: “Hand off” shows the target program’s name when handing off to Qwen Code or another ACP program.
- Scheduled tasks: View replies from Claude Code runs with long prompts. Continuing the chat includes the previous chat history.
- Scheduled tasks: OpenCode presets can load the model list when they specify a service. Codex presets detect reasoning effort even when they include other `-c` arguments.
- Android: The home screen shows one row per session and groups new replies from other hosts into one row.
- Android: SSH host entries and terminal titles show which host the connection goes through.

## 2.16.0

- Chat: Codex sessions share a background service, so starting a new session or sending a message after sleep no longer requires waiting for Codex to start.
- Chat: OpenCode sessions keep their background service while asleep, so sending another message no longer requires waiting for startup.
- Scheduled tasks: Only requests for confirmation and startup failures appear in Needs Attention and trigger notifications by default. You can also enable “Notify on Completion.”
- Scheduled tasks: “Continue conversation” opens a new chat session that picks up where the current run left off.
- Android: The home screen has Sessions, Tasks, and SSH tabs. Run history shows the reply first and lets you view the terminal and continue the chat.
- Android: Added settings for appearance, language, terminal font size, keeping the screen on, sound and vibration, authentication on launch, and automatic update checks.
- Android: Update notices now appear as a small badge in the top bar. You can skip a version, and updates download automatically when connected to WLAN.
- Android: All pages support landscape. Terminal keys and the input box share one row in landscape.
- Android: Cancel adding a host or retry if the connection fails.
- Android: “Don’t Ask Again” requires confirmation. Unsent messages are saved per session.
- Android: View archived content directly. New SSH hosts are added to the list only after a successful connection.
- Android: Tables in replies display in columns, and diffs show line numbers.
- Android: Scrolling back in chat no longer stutters.

## 2.15.0

- Chat: Automatic retries show the reason and progress. If a request fails, Kuai explains why and offers a one-click retry. When the context is full, compact it with one click.
- Chat: Compaction shows progress and reports the context size before and after compaction when it finishes.
- Chat: Kuai shows a notice if the program produces no output for 3 minutes or is still running 10 seconds after a stop request. You can force quit.
- Chat: When you reach a usage limit, Kuai shows the affected tier and when the quota resets or work resumes automatically.
- Chat: Kuai asks whether to compact a long, idle chat before resuming it. Set the automatic compaction threshold and default behavior in Settings.
- Chat: The mode button is always visible next to the input box. You can also choose a mode when creating a session.
- Chat: Startup failures show the reason in chat. On Chinese-language Windows, Kuai also explains how to install a missing program.
- Chat: Set an ACP command in a preset to use other ACP-compatible programs in chat. Sign in from Kuai when required.
- Added built-in presets for Qwen Code, Kimi Code CLI, and GitHub Copilot CLI. Kuai shows installation commands for missing programs. On hosts with customized presets, use “Restore Built-In Presets” on the Presets page to add them.
- Sessions also keep the host awake while waiting for confirmation or a response.
- Android: Get notified when a session needs attention. Allow or deny commands awaiting confirmation directly from the notification. The home screen gathers sessions needing attention across all hosts.
- Android: Change the model, reasoning effort, and mode in chat. Recall queued messages, view older chat history, and choose a mode when starting a chat.
- Android: Chat also shows statuses and buttons for retries, compaction, and unresponsive programs.
- Android: Fixed chat getting stuck on “Connecting” after reconnecting.

## 2.14.0

- Moved session archives to a searchable “Archived” page at the top of the sidebar, grouped by project. The sidebar lists only projects with sessions.
- Archiving or ending the last session in a project automatically switches to another session.
- Android: Archives are now under “Archived” at the bottom of the home screen.
- Updating the daemon no longer leaves old processes running for active chats. Interrupted turns resume automatically.

## 2.13.0

- Android: View scheduled tasks and run history, enable or pause tasks, and run them immediately.
- Android: Use “View Changes” in the session menu to see workspace changes and file diffs.
- Android: The SSH page lists hosts by group and lets you add hosts, open SSH terminals, and run quick commands. Verify the host key on the first connection and enter passwords on your phone.
- Android: A terminal opened from the computer immediately fits the phone’s width. Pinch to adjust the font size.
- Android: The new session page collapses options while you type so the input box stays visible.

## 2.12.0

- The phone connects only to the computer that added it. It reaches the other listed hosts through that computer and syncs the host list accordingly.
- Settings → Phone: Set the address your phone uses to connect to this computer and check that it can connect before adding it.
- Remove any phones you previously added individually from the computer, then scan the QR code again. Both the desktop and Android apps require 2.12.0.
- Android: Other hosts show "Unavailable" when the computer can't be reached. If the public key is removed, Kuai prompts you to scan the QR code again.
- Update prompts always show the latest version.

## 2.11.0

- Android: Kuai checks for updates automatically and downloads and installs them in one tap. You can also check manually in Settings. Older versions require a one-time manual installation of this release.
- Android: Added support for connecting to Windows hosts.

## 2.10.1

- Fixed the error writing administrators_authorized_keys when adding a phone to a Windows host. Kuai writes the file automatically over SSH and shows a UAC prompt when you add a phone on this computer.
- Kuai now reads the Windows host's public key and generates the QR code when you add a phone.

## 2.10.0

- The Android app ships in the same release and uses the same version number as the desktop app: `kuai-android-<version>.apk`
- Choose a host from the SSH page as the phone's jump host. The jump host doesn't need kuaid installed. Requires Android app version 2.10.0.
- Terminals and their programs keep running when kuaid exits unexpectedly on a Linux host. Kuai reattaches to them when you reconnect.
- Temporary keys expire immediately when you cancel or invalidate phone setup.
- Jump host setup labels public and private addresses and fills in the address when you make a selection.
- Input hints label examples with "e.g., …" and show the default for fields that use one when left blank. Hints no longer look like entered values.
- Proxy settings show "No proxy in use" when no proxy is configured.
- The Daemon page shows whether the daemon starts at boot or at sign-in and puts sleep prevention status on its own line.
- Shortened about 330 UI and command-line strings.
- Android: Scanning a QR code that requires a newer version prompts you to update.

## 2.9.0

- Settings → Phone: Scan a QR code to add an Android phone. You can set a jump host to reach private hosts and view or remove phones you've added.
- Android app version 0.1.0 ships separately (android-v0.1.0).
- The confirmation dialog also shows the command Codex will run when it asks to read or search files.

## 2.8.0

- Open the SSH page from the welcome page or press Ctrl+Shift+H.
- The daemon now stores SSH passwords and private key passphrases. The UI and CLI show and clear the same credentials.
- SSH logins through a jump host now support a second authentication step even when a private key passphrase is required.
- Preset variables such as `$branch` now expand for the repository on the Sessions page, when creating a session, and in the CLI.
- Terminal idle detection now uses only the program's activity. Selecting "Resume" deletes the archive once the program is running normally.
- Kuai warns before removing a worktree if another window has unsaved files or an operation in progress.
- Moved diff parsing, side-by-side comparison, and search for large changes to the background to keep the UI responsive.
- On the Compare page, jumping to "All Commits" ignores the previous filter. Kuai uses file history to look up earlier versions.
- When a preset uses a relative path for `--settings`, quota notices use the absolute path instead of attributing usage to the default login.
- The session list hides unsupported Antigravity sessions when a Kuai version earlier than 2.4 connects.
- Failure notifications now name the failed operation, include the original error, and let you copy it in one click.
- Chat failures now show "Failed" in both the UI and the CLI.
- Git operations that write to the repository now show the updated state as soon as they finish, without rereading the repository.

## 2.7.0

- Fixed reliability issues found in a full review. Writes, overwrites, and cleanup now check before proceeding and preserve data on failure.
- Scheduled worktree cleanup treats new ignored files outside cache directories as changes and keeps the worktree.
- A scheduled task counts as run only after Kuai delivers its command. `kuai task run --wait` waits for that command to finish and accepts `--timeout`.
- Scheduled task logs show the actual start time in the host's time zone and explain why a chat couldn't be resumed.
- Opening a terminal or resuming from sleep now waits for the proxy to be ready. If the proxy settings change while waiting, Kuai uses the new settings.
- Startup tasks that use saved Windows passwords now run without elevation, with separate tasks for each account on the same computer.
- Kuai leaves a program running if it can't save the terminal state before sleep. Selecting "Resume" keeps the archive if Kuai can't reconnect to the original chat.
- Terminal IDs are no longer reused after a restart. You can drag to select text, copy it, and page through archives and task replays.
- You can withdraw queued chat messages. Messages in flight are preserved when you switch away or the chat page is rebuilt.
- Kuai reports an error if it can't load the OpenCode model list instead of showing an empty list.
- Kuai uses the most recently retrieved quota for each subscription. If `kuai quota --refresh` fails, it explains why and exits with a nonzero status.
- Clicking a localhost address in an SSH terminal prompts you to add port forwarding instead of opening it on this computer.
- The initial directory and "Open in Terminal" on the SSH page now support Windows hosts. If public key installation fails, Kuai shows how to install it manually.
- Choose "Transfer New Files Only" when an SSH transfer finds files with the same name.
- SSH host details now show the actual port forwarding status. When rules change or are deleted elsewhere, outdated listeners on this computer stop.
- "Open Terminal" is unavailable while the SSH edit page has unsaved changes.
- Repositories with unsaved files stay in the list. Removing any other repository also closes its tabs.
- At least one workspace must remain, and workspace names must be unique. CLI edits to presets or hosts report a conflict if the same entry was just changed elsewhere.
- The Git page warns that the change list is incomplete when more than 20,000 files have changed. Kuai no longer incorrectly reports an interrupted clone as canceled.
- Quick Open tells you when it searched only the first 100,000 files.
- When you launch a preset with variables such as `$branch` from the Sessions page, Kuai explains that they expand only on the Git page.
- Pinned directories in the Files sidebar now use the same context menu as the directory tree.
- Canceling a download prevents an already downloaded update from installing on the next launch. If file replacement fails, Kuai keeps the original file and reports its location.
- After updating during automatic startup, Kuai still starts minimized and opens the requested directories.
- Uninstalling also removes the daemon's startup entry and the scheduled task that stores the Windows password.
- Kuai asks before restoring a default shortcut that conflicts with another action. Ctrl+Shift+V is reserved for terminal paste.
- Kuai compares mapped directory paths using the host's rules, including case-insensitive matching on Windows hosts.
- Kuai no longer overwrites unreadable review notes files and reports save failures.
- Corrected spelling and singular and plural forms in the English UI.

## 2.6.0

- Repositories on the Git and Files pages now appear in a single row of tabs below the title bar, as in Fork. Drag to reorder tabs, pin repositories or subrepositories, and find tabs that don't fit in the dropdown on the right.
- Use "+" in the tab bar to add a repository already on this host directly to the current workspace.
- You can now pin directories in the Files sidebar.
- Click "Resume" to wake a sleeping terminal. The banner matches the archive banner.
- Completed scheduled task runs open on the right with terminal colors preserved and "Continue conversation" in the banner.
- Long mapped paths in the Hosts page's repository list no longer crowd out the Branch and Changes columns.
- Added `kuai session wake`.

## 2.5.0

- Idle AI terminals (Claude Code, Codex, OpenCode, and Antigravity CLI) automatically sleep to free memory and resume the original chat when you type.
- Sleeping sessions stay in place in the sidebar and appear dimmed. AI terminals are kept as sleeping sessions after the daemon or computer restarts.
- You can mark a session "Don't Sleep Automatically." Open sessions stay awake.
- Sessions go to sleep after 6 hours of inactivity by default.
- Fixed `Cannot resume a Guardian review thread` when resuming an archived Codex session.
- Resuming an archive deletes it only after reconnecting to the original chat.
- Added `kuai session no-sleep`.

## 2.4.0

- Sessions keep the host awake while they're working. You can turn this off under "Daemon."
- Chat sessions sleep after 30 minutes of inactivity to free memory and wake when you send a message.
- Hand off a chat session and its chat history to another AI program so it can pick up where you left off. Kuai prompts you to hand off when your quota runs out.
- Add review notes to individual lines of local changes and insert them into a session as a single message.
- Start a new session in a new worktree and choose whether to delete the worktree when the session ends. Worktree settings are under Manage This Host → Repositories.
- Added "AI Programs" to "Manage This Host" to view versions and sign-in status, install and update programs, and sign in.
- Scheduled tasks can run a check before starting and skip the run if the check fails.
- Antigravity now supports chat sessions.
- Improved the accuracy of "Running" and "Needs attention" statuses for Claude Code and Codex terminals launched by Kuai.
- You can now click paths that contain parentheses, such as "Tutorial（New Edition）.pdf", in terminals and chats.
- Added `kuai awake`, `kuai sleep`, `kuai worktree`, and `kuai programs`.
- Added "Windows Password" under "Daemon" on the Hosts page. The daemon can now read Windows Credential Manager even when no one is signed in to the Windows host, including for Antigravity CLI sign-in.
- If a Windows host is configured to start at boot and has a saved Windows password, the daemon starts and resumes scheduled tasks at boot without anyone signing in.
- Connecting to a Windows host with a saved password automatically sets the host's Windows password.
- Added `kuai daemon password` to view, set, or clear the Windows password from the CLI.
- Fixed terminals and scheduled tasks being unable to access directory junctions and symbolic links, such as those used by nvm for Node.js, when the daemon was started over SSH on a Windows host.
- "Confirm Host Key" now shows verification commands for both Linux and Windows hosts.
- If Git is missing or outdated on a Windows host, Kuai suggests installing or upgrading it with winget.
- After installing Git on a Windows host, reconnect to use it without restarting the daemon.
- If Git isn't found on a host, Kuai shows "git not found" instead of incorrectly reporting "Not a Git repository" when you open a repository.
- Claude Code quota and model lists load faster without starting MCP servers.
- Fixed model listing for OpenCode 2.4 and later.
- The CLI shows errors from the current chat turn, and `--wait` exits with status 1 if the turn fails.

## 2.3.0

- Repository status, history, changes, comparisons, recovery, and related reads now go through kuaid on the host. Repositories on this computer use this computer's kuaid.
- kuaid now also handles staging, committing, switching branches, merging, rebasing, pushing, cloning, and related operations.
- Commit history loads on demand, so large repositories open faster and remote repositories use much less bandwidth.
- If commit history hasn't fully loaded, the host searches it without downloading every commit.
- Added `kuai repo status`, `kuai repo fetch`, and `kuai repo pull` to check status, fetch, or pull for repositories in the list in bulk.
- Fixed clipped filenames for files with short diffs in commit details and on the Compare page.
- Fixed subsequent scheduled runs being skipped after an AI program finished responding.
- AI programs in scheduled tasks now exit after they finish responding and have been idle for 10 minutes. Removed "Keep Session" from AI tasks.
- Select "Continue conversation" from a scheduled task run. Runs you haven't viewed are marked "Needs attention."
- You can now select "Resume" for OpenCode and Antigravity CLI sessions under "Archived."
- The SSH sidebar is narrower by default. Resizing it no longer affects other pages.

## 2.2.0

- This computer's kuaid now manages the host list, passwords, and SSH connections. All Kuai windows and the CLI share one SSH connection per host.
- Added `kuai host` to add, edit, remove, and test hosts, save passwords, and forward ports from the CLI.
- Added the global `--host <host>` option to manage a host's sessions, repositories, and more from this computer. `--host A>B` connects to B through A.
- When connecting through another host, that host uses its saved password to sign in to the destination host.
- Port forwarding now works for hosts reached through another host.
- On Linux, host passwords are now stored beside the host state file in a file only the current user can read. See `kuai daemon paths` for its location.
- Merged the terminal and chat CLI commands into `session` and removed `term` and `chat`.
- Added the kuai skill. Install it under Manage This Host → Presets or with `kuai skill install` so Claude Code, Codex, OpenCode, Antigravity CLI, and other programs can use `kuai`.
- Added `kuai models` to list the models, reasoning effort levels, and permission modes available to a program on the host.
- `kuai session new --chat` now accepts `--mode` to set the permission mode and `--wait` to wait for the first reply.
- Terminals now support `kuai session send --wait` to wait for the command to finish and print new output. Set the maximum wait with `--timeout`.
- Claude Code and Codex chat sessions now also set `KUAI_TERM`.
- The sign-in password prompt now identifies the host.
- Switching hosts from the management page opens the selected host's management page.
- Fixed the password prompt reappearing after you click "Cancel."
- Fixed connection failures on Windows hosts with NoDefaultCurrentDirectoryInExePath set.
- Fixed a hang when connecting through a Windows host to a host listed under it.

## 2.1.0

- Renamed the CLI from `kuaid` to `kuai`. The daemon is still called kuaid.
- `kuai` is now available on PATH automatically through the user Path on Windows and `~/.local/bin` on Linux, even in terminals you open yourself.
- The Linux .deb package no longer provides `/usr/bin/kuai`, so `kuai` in a terminal runs the CLI.

## 2.0.0

- Added the `kuaid` CLI to view and manage sessions, terminals, chats, archives, repositories, workspaces, presets, scheduled tasks, SSH hosts, and files on the host.
- Run `kuaid` directly in terminals opened by Kuai. Programs such as Claude Code can use it to open terminals, type text, and read the screen.
- kuaid errors from the host now use the UI language.
- On Windows, kuaid now accepts only named pipe connections from the same account and no longer listens on a local port.
- Configure a host proxy under Manage This Host → Daemon. Terminals, chat sessions, and Git operations on that host use it for network access. SSH connections are exempt.
- New sessions, scheduled tasks, and automatic resumption after usage resets now wait for the proxy to be ready.
- Proxy settings now offer "Launch OpenCode with --standalone" so OpenCode uses the proxy without connecting to an existing background service.
- Session names are stored on the host and shown consistently across computers and in the CLI.
- Sessions with the same name are distinguished by a "#number" suffix.
- Kuai reopens to the Files or SSH page if you were on that page when you quit.
- Update Kuai to 2.0 on every computer. Kuai 1.x can't connect once the host's kuaid is upgraded to 2.0.
- Fixed kuaid spawning an extra console process on Windows for every connection.
- Fixed an extra "[Image]" appearing when pasting images copied from WeChat or QQ.
- In Chinese-language PowerShell, Kuai now shows a warning when you try to launch a program that isn't installed.
- Fixed the missing-program banner covering terminal content.
- Fixed the bottom row of the commit box getting clipped when the box is narrow.

## 1.43.0

- Replaced the group tree on the SSH Hosts page with a group pane. Clicking "New Connection" narrows the left sidebar and slides the group pane over it.
- Importing electerm bookmarks now preserves nested categories as matching groups.
- Fixed clipped search box placeholder text and long host names in the sidebar on the SSH Hosts page.

## 1.42.0

- SSH host groups can now be nested in a tree on the left of the Hosts page. Select a group to see its hosts and all hosts in its subgroups. Drag host cards onto a group to move them.
- Subgroups inherit any unspecified username, key, jump host, and color from their parent. Host details and forms show which group each value comes from.
- New Claude Code chats default to "Full Access" and launch under Kuai's own entry point name.
- Clicking a session in the Sessions sidebar immediately clears its "Needs attention" status.
- Selection and hover highlights are more visible. Single-choice popups show a checkmark next to the selected option.
- Quota now shows how much you've used this week. The collapsed view shows one row per subscription with usage for the 5-hour window and the current week.
- The details pane on the Sessions page is collapsed by default.
- You can click to open paths in chat questions, confirmations, plans, prompts, and errors.
- Fixed quota and the session list failing to recognize programs when a preset command starts with an environment variable assignment, such as `CLAUDE_CONFIG_DIR=… claude`.

## 1.41.0

- Added "Quota" at the bottom of the Sessions sidebar. It shows usage for each Claude Code, Codex, and Antigravity CLI subscription on the host. Expand it to see when each limit resets.
- Search the model picker in chat sessions when many models are available.
- Codex chats offer a choice of speed, and Claude Code chats offer Fast Mode (billed as extra usage).
- New Claude Code and Codex chats default to the "Auto" permission mode.
- Permission mode descriptions now use each program's own terminology.
- The details pane lists all sessions for the repository and highlights the current session. It no longer jumps when you switch sessions.
- Appearance settings warn when the selected font doesn't support Chinese. The terminal's "Chinese Font" setting lists only fonts that support Chinese.
- Fixed Codex skipping prompts in "Ask Every Time" mode when automatic review was configured.

## 1.40.0

- Added an "SSH" page. Add an SSH host and open a terminal without installing anything on it. The host for the current window starts the connection, which stays open after you close Kuai.
- Group SSH hosts, configure a jump host and a command to run after connecting, and import hosts from ~/.ssh/config or electerm bookmarks.
- The dual-pane SSH file transfer view moves files and directories between this computer, the current host, and the SSH host. Drop a file into the terminal to upload it.
- The host keeps SSH port forwarding (local, remote, and dynamic) active and reconnects automatically after a disconnect.
- Added SSH quick commands, key management (generate, import, and install on hosts), side-by-side terminals with simultaneous input, host load monitoring, and output logging.
- Presets are now stored on the host and shared by devices connected to it. Edit them under Manage This Host → Presets or copy them from another host.
- Presets previously stored on this computer are automatically merged into each host's presets the first time you connect.
- You can click to open paths and URLs in chat replies.
- When a Claude Code or Codex chat session hits its usage limit, the host automatically sends "continue" when usage resets. You can turn this off in Settings.
- Click an image in the chat input box to enlarge it. Output from commands such as /usage preserves line breaks and indentation.
- When a chat session edits files in another worktree, the details pane switches to that worktree.
- Fixed environment variables set with --settings in preset commands, such as those used to change the configuration directory, not taking effect in chat sessions.
- Fixed duplicate repository listings on a Windows host’s Sessions page when chat sessions were created from another computer.
- Fixed closed windows reopening on the next launch and window titles failing to update after a host was renamed on Linux.

## 1.39.0

- Added chat sessions: Kuai runs Claude Code, Codex, and OpenCode directly, streams replies character by character, and collapses each turn’s activity into one line.
- Approve requests, answer questions, and switch models, reasoning effort, and permission modes from the chat input box. Chat also shows context and quota usage.
- Chat sessions run on the host and keep working after Kuai closes or disconnects. Archived sessions can be viewed read-only or resumed with “Continue.”
- Redesigned the New Session page: Paste or drop images and files, choose Chat or Terminal in the lower left, and filter repositories by workspace.
- Removed the experimental “Claude Code Chat View” and the “Chat / Terminal” switch from the session toolbar.
- Fixed an automatic Enter keypress selecting “Upgrade Now” when Codex starts in a new terminal or scheduled task.

## 1.38.0

- Redesigned the Git and Files pages: Moved repositories to a collapsible left sidebar, removed the workspace and repository tab row, and removed the icon column shown when the sidebar was collapsed.
- Added text labels for Fetch, Pull, Push, and Stash in the toolbar and a right-hand details panel showing the host, directory, workspace, and repository sessions.
- Moved open files to the Files sidebar. When no files are open, the sidebar lists changed files.
- Turned the Local Changes commit form into a card, put changes and the editor in rounded containers, and moved staged changes directly below unstaged changes.
- Changed the “Sessions,” “Git,” and “Files” title bar buttons to a segmented control.

## 1.37.1

- Chat view loads recent messages first in long sessions. Click “Show Earlier Messages” to load older ones.
- Fixed the chat input box showing the previous model after switching models.

## 1.37.0

- Redesigned the Sessions page: The sidebar groups sessions by repository, with one row per session and no tab bar. A new details panel shows the branch, changes, and other sessions for the repository.
- Redesigned chat view: Switch models, reasoning effort, and modes or approve and deny requests in the input box. Terminal panels such as `/usage` appear directly in chat view.
- Updated the default dark and light color schemes.
- Sessions are archived automatically when they end. View the last screen and chat under “Archived” in the sidebar, or use “Continue” to resume Claude Code and Codex sessions.
- Added “Archive” to the session context menu. Closing an AI session archives it, and “End” is now “End and Delete.”
- Customize the font and font size for the interface and chat view in Settings → Appearance.
- Terminals use a non-Store version of PowerShell 7 when both Store and non-Store versions are installed.
- Chat view shows Claude Code’s progress notes, which are labeled “summary” in the terminal.
- Fixed a 1.36.1 issue where scheduled tasks wrote Claude Code’s directory trust to the directory specified by `--settings` but still prompted for trust at runtime.
- Chat view checks the terminal screen before approving, denying, or sending to prevent accidental approvals or text being sent to the shell.
- Chat view preserves drafts and attachments if sending fails or you switch terminals mid-send.
- Chat view shows messages from subagents as single-line notices instead of user messages.
- New sessions appear at the end of their repository’s list instead of being inserted in the middle.
- Scheduled tasks in PowerShell and cmd paste the prompt after the program starts, preserving quotes and special characters.
- Scheduled tasks keep worktrees when they can’t count changes and preserve worktrees and branches with new commits or staged changes.
- When a scheduled task is edited in two places, the second save reports a conflict instead of overwriting the first.
- Fixed scheduled task run records pointing to the wrong terminal after a daemon restart and tasks running extra times or being skipped during daylight saving time changes.
- One-time tasks still run at their original scheduled time after a manual run, even if the test-run session is still open.
- Ctrl-click file links created by Claude Code in the terminal to open them. Links in the form `path#L12` jump to the specified line.
- File links in chat view open on the Files page. Kuai notifies you if a file can’t be found.
- Custom commands escape branch and file names for the shell in use.
- Patch exports use fixed path prefixes and include all untracked files, including those in stashes.
- Failing to apply a patch as a commit no longer aborts an existing `git am`. Reversing a rename patch preserves the original file.
- Restoring a file version no longer deletes files outside the working tree or files that couldn’t be read.
- Organizing commits to push now supports branches that have diverged from upstream. If validation fails, the list and explanation are preserved.
- Pulls can now be undone.
- Disabling a host first completes writes already received for mapped directories. Disabling a jump host also stops associated hosts and port forwarding.
- Kuai warns about Git operations in progress when you close a window or quit.
- Add a host from the welcome page on first use.
- Fixed a UI crash when a path or duration contained Chinese text.
- Uninstalling preserves directories and session records for tasks without a repository and explains how to stop remote daemons.

## 1.36.1

- Fixed chat view getting stuck on “Claude Code is not running in the terminal” when Claude Code used `--settings` to change its configuration directory.
- Scheduled tasks mark directories as trusted for Claude Code using the configuration directory set in `--settings`.

## 1.36.0

- The experimental chat view groups activity by turn. When a turn ends, its activity collapses into one line above the reply and the files changed in that turn.
- An in-progress turn shows only its current step. Click it to expand that part.
- Confirmation prompts stay above the input box. Send an explanation to deny the request, or enter only an option number to select it.
- Consecutive file changes are grouped on one line. Paths are shortened from the start when they don’t fit.
- Fixed some confirmation prompts showing only the English question and omitting the command to run or the changes.

## 1.35.0

- Adding a host and opening its “Connect” page now use the same form. Removed the “Edit Host” dialog.
- Enter the host address, port, username, and password in separate fields. Paste a full “username@address:port” string or ssh command to fill the fields automatically.
- Password authentication is the default when adding a host.
- The right side of the “Connect” page shows connection status and lets you reconnect, diagnose, or disable the host.
- The Add Host page lists host requirements before connecting and keeps the failure reason visible if the connection fails.
- Updated Add Host, New Session, and Manage Host with more formal wording and removed how-to text.
- The session list no longer shows other disconnected hosts at the bottom.

## 1.34.0

- Added a single-page host setup: Enter “username@address” to connect. Progress and errors appear on the right, and the host is saved only after it connects.
- “Manage Host” now manages only the current host’s repositories, connection, daemon, and directory mappings.
- Workspaces are now repository tags used for filtering. Click the tag in a repository row to edit it. Removed the “Manage Workspaces” page.
- New Session is now a single page. Enter your first message, choose a repository, program, model, and reasoning effort, and press Enter to start.
- Start a session in a directory outside a repository by choosing “Other Directory…” in the repository picker.
- Disable a host to stop connecting to it while keeping its configuration.
- Removed the tray icon. Closing a window closes only that window. Closing the last window quits after confirmation, which can be disabled in Settings.
- Removed the counts of sessions awaiting review from “Sessions” in the title bar and from the host menu.
- New workspaces and scheduled tasks use the window’s host without asking you to select one.
- Fixed scheduled task prompts being executed as commands when the program hadn’t started.
- Fixed closed windows reopening on the next launch.

## 1.33.0

- Each window now shows one host, with “Sessions,” “Git,” and “Files” side by side in the title bar. Removed the repository tabs.
- Use the top-left host button to switch hosts, open a host in a new window, or open “Manage Host.” Each host can have multiple windows, which are restored on the next launch.
- The left sidebar shows the session list, repository sidebar, or directory tree depending on the page. All three pages share the same collapsed or expanded state.
- “Sessions” lists only repositories with sessions on the current host. “New Session” can filter repositories by workspace.
- Start a session without selecting a repository to run it in a temporary directory on the host.
- Moved “Scheduled Tasks” to the Sessions sidebar. Click a task card to open its details.
- Added a row above “Git” and “Files” with a workspace dropdown and its repositories. Subrepositories are in the “⌄” menu after the current repository.
- Moved all terminals to Sessions and removed the separate terminal page for each repository. Press Ctrl+Backtick to see sessions for the current repository.

## 1.32.0

- Terminal tabs that don’t fit on the Sessions page go in “⌄ N.” Drag terminals to reorder them. Tools on the right moved into “⋯.”
- Scheduled tasks can run in their own directories without a repository.
- When saving a scheduled task, mark its working directory as trusted for Claude Code, Codex, or Antigravity and select a model from the host’s list.
- Simplified the interface by showing just the data when available and removing prompts and descriptions that duplicate buttons or headings.
- Fixed losing unsent text and images when switching away from chat view.
- Fixed scheduled task prompts being lost when the model name contains spaces.

## 1.31.1

- Fixed missing or duplicated messages in compacted sessions and missing results from parallel tool calls in chat view.
- Chat view shows messages Claude Code inserts while working. Expand the chat compaction divider to see the summary.
- Chat view opens very long sessions faster.

## 1.31.0

- Added the experimental “Claude Code Chat View” in Settings → Terminal → Experimental Features. Terminals running Claude Code can switch to chat view.
- Chat view shows Markdown replies, images, tool calls, and file changes. Claude Code confirmation requests appear as buttons.
- Send messages and images directly from chat view, and stop Claude Code while it’s working.

## 1.30.0

- Kuai detects npm-installed AI assistants such as Codex when started manually in the terminal and notifies you when they stop.
- Programs launched through cmd or Git Bash are identified by the program itself instead of cmd or bash.
- Terminal names omit status symbols added by AI assistants and keep only the icon on the left.
- Manually started AI assistants that don’t set a title, such as Antigravity, display their preset name instead of pwsh.
- Codex terminal names omit the trailing directory name when it matches the repository name.
- Kuai also uses OpenCode and Antigravity progress messages to detect activity and sends notifications for brief bursts of work that resume on their own.
- Actions whose results are already visible, such as switching, pushing, fetching, or copying, no longer show pop-up notifications. Remaining notifications use one sentence.
- Hosts in the Tasks sidebar show connection status only when disconnected.

## 1.29.0

- View scheduled task runs and continue entering input on the Tasks page. Runs no longer appear on the Sessions page.
- “Tasks” in the title bar shows how many runs are awaiting review. “Go To” in a notification opens that run directly.
- Convert a scheduled task run to a regular session to move it to the Sessions page and exclude it from the task’s retained session count.
- Scheduled tasks can run custom commands.
- The host and repository are no longer prefilled when creating a scheduled task.
- AI terminal silence, review status, and their timers now reflect active work only. Idle Claude Code update checks, hints, and chat compaction no longer count as output.
- Fixed missing review notifications when a preset command runs a script such as a .cmd file.

## 1.28.0

- Added scheduled tasks that open a terminal on the host at the scheduled time and run the selected terminal preset with an optional model, reasoning effort, and prompt.
- Scheduled tasks use the host’s time zone and run even when Kuai is closed or your computer is asleep. Choose a common schedule or enter a cron expression.
- Scheduled tasks can run in a new worktree. Unchanged worktrees are deleted when the session ends.
- Run history shows the duration and last line of output. Open the session or view its last screen.
- Added a “Daemon” section to the host page to check status, enable startup at boot, and restart the daemon.
- Terminals opened by scheduled tasks have a clock icon on the Sessions page. Multiple runs of the same task are grouped into one row.
- Prompts for pausing, continuing, or aborting “Organize Commits” use “organize.” Rebases started in the terminal still use “rebase.”
- Notifications for completed background preset commands stay visible until you view the output or dismiss them.

## 1.27.0

- Expanded Quick Open (Ctrl+P) into a command palette for finding and acting on repositories, commands, branches, tags, and files in one place.
- Interactive rebase is now the full-page “Organize Commits” view. Reorder, reword, squash, or drop commits, or pause to edit or split them. Branches pointing to those commits can move with them.
- Export or copy local changes, commits, stashes, and comparisons as patches. Apply a patch from a file, the clipboard, or by dragging it in. Kuai checks patches before applying them.
- Restore a file to its version in a commit or immediately before it.
- Step back through older versions with line-by-line blame, or browse a directory’s history.
- Commit hook output appears live. If a hook fails, Kuai keeps the commit message and lets you view the output or skip the hook.
- Added “Squash into an Earlier Commit” and the option to skip hooks when committing.
- Open repositories, commits, and branches in a browser and create pull or merge requests on GitHub, GitLab, Gitee, Gitea, and Bitbucket.
- Undo rebases, commit reorganization, resets, merges, pulls, and commit amendments.
- Kuai warns before a merge if there will be conflicts. Resolved conflicts can be reopened and resolved again.
- Pin branches and select multiple branches or tags in the sidebar to push or delete them in bulk.
- Stash only staged changes or keep staged changes in place. Rename a stash or turn it into a branch.
- The commit graph can show stashes and follow only first parents.
- Add preset commands to commit, branch, and file context menus.
- Drag tabs to reorder them.
- Notification buttons wrap to the next line when they don’t fit.
- Fixed Ctrl+Enter splitting a line when pressed in the middle of a commit message.

## 1.26.0

- Kuai still notifies you when a terminal stops and waits for input, even if the window is minimized or in the tray.
- The sidebar collapses automatically if a side-by-side diff won’t fit. If more room is needed, the panes stack vertically. Long lines wrap within their own pane.
- Open terminals side by side from the context menu or the toolbar’s “Side by Side” action, then add more terminals to the view.
- If Claude Code isn’t installed, Kuai shows the official installation script. Click “Run” to install it.
- The Sessions page shows “Unstable Connection” when a host hasn’t responded for 8 seconds.
- After connecting, you can save the password or private key passphrase you entered.
- Open a repository, create a project, or clone a repository on this computer from the welcome page.
- Less common host setup options moved under “Advanced Options.” The dialog scrolls on short screens.
- The host key confirmation dialog recognizes OpenSSH 10 prompts.
- Stop port forwards to this computer from the notification or the ⋯ menu on the host page.
- Added “Switch to English Input When Clicking the Terminal” in Settings (Windows).
- Error notifications stay visible. If git can’t be found, open its download page directly.
- The message shown when no remote is configured includes an “Add Remote…” button.
- When a merge has conflicts, the commit message box is prefilled with an editable merge message.
- Merging, cherry-picking, or stashing opens author settings if no commit author is configured. If the host has no author configured, the settings apply to all repositories by default.
- Newly opened repositories start on “Local Changes.” Create files directly from the Files page of an empty repository.
- When a push to GitHub requires authentication, Kuai prompts you to use a personal access token.
- The active terminal tab on the Sessions page shows its full name.
- Added a tip the first time the window is minimized to the tray and when message tick marks first appear.
- System notifications show the status and the terminal’s last line on separate lines.
- If winget is unavailable, Kuai tells you first and lets you open the WinFsp download page yourself.
- Diagnostics omit “Mapping” if mapping has never been used.
- After uninstalling, Kuai explains that kuaid is still running on remote hosts and how to remove it.

## 1.25.0

- The first-launch welcome page guides you through connecting to a host or opening a repository on this computer. After connecting, browse repositories in the host’s home directory or create a project.
- The merge editor now stacks the panes: Current and Incoming, with an optional common ancestor, are on top. Edit the result below and jump to the next conflict after accepting a change.
- Fetch, Pull, and Push now have a primary button and a dropdown menu. The last fetch time appears below the branch name.
- View full push and pull output, including server hook messages, in the “Output” panel at the bottom.
- Undo discarded changes with Ctrl+Z.
- The Sessions page distinguishes running terminals, terminals waiting for you, and idle terminals. Terminals from disconnected hosts remain visible, and Kuai notifies you of new output while you were away.
- Rename terminals, and terminals of the same type are numbered automatically. Select 2–4 terminals to view side by side. Press F6 to switch between the sidebar and the terminal.
- Added a “Shortcuts” page in Settings to customize shortcuts, including shortcuts for new terminal presets.
- Switch Local Changes to a single list and stage files using checkboxes.
- Ctrl-click or Shift-click to select multiple commits for batch cherry-picking, reverting, squashing, or patch export. Select two commits to compare them.
- From commit details, view and save copies of all files as they existed at that commit.
- Configure an external diff or merge tool: Beyond Compare, WinMerge, Meld, KDiff3, P4Merge, VS Code, or a custom command.
- Drag a branch from the sidebar onto the current branch to merge or rebase.
- As the window narrows, the sidebar, file list, and commit box give way in that order. Reduced the minimum window size to 720×480.
- Adjust the code font size and Tab width in Settings. Hold Ctrl and scroll over changes to adjust the font size there.
- Added Ctrl+Shift+F for Fetch, Ctrl+Shift+L for Pull, Ctrl+Shift+P for Push, and Ctrl+Shift+S for Stash.
- The Open Repository dialog shows the current directory’s status and lets you create folders and show hidden directories.
- The Workspaces page follows the current host and supports adding multiple repositories at once.
- Kuai checks file contents before discarding changes or overwriting files and cancels the operation if the files change while you confirm.
- Kuai checks the staging area before committing and stops if it differs from what the interface shows.
- Kuai asks for confirmation before marking a file as resolved if it still contains conflict markers.
- Kuai asks for confirmation before amending a pushed commit and reports the result as unknown if the connection drops during a push.
- Choose a remote before pushing a new branch for the first time.
- If a commit fails because no author is configured, Kuai opens author settings.
- When files are filtered, “Stage All” stages only the listed files.
- Before uploading, Kuai lists the files that would be overwritten and lets you upload only new files.
- Open localhost addresses printed in a host terminal on this computer through SSH port forwarding.
- Ctrl-click a host file path to open a copy, even if the file is outside the repository.
- Hover over and open long paths in the terminal even when the program wraps them across lines.
- Press Alt+V to send clipboard images in terminals on this computer too.
- If a preset program isn’t installed, the terminal shows the installation command at the top.
- File uploads continue when you switch terminals on the Sessions page.
- If an AI assistant is running when you close the window, Kuai first asks whether to minimize it.
- The connection test reports missing or outdated git or an unsupported CPU architecture on the host and provides installation commands.
- The host key confirmation dialog explains how to verify the fingerprint. Credential prompts identify whether you need an SSH password, a private key passphrase, or repository credentials and ask you to try again if the entry is incorrect.
- Uploading kuaid on the first connection no longer prompts for the SSH password a second time.
- When adding a host, you can select it from ~/.ssh/config.
- The Compare page can show just the changes introduced by one side.
- Right-click branches and tags in the commit graph for available actions, or double-click to check them out.
- Line-by-line blame opened from commit details or Compare shows the file as it was in that commit.
- The merge editor supports GBK-encoded files and retains unsaved choices when closed.
- When you open a repository with changes, Kuai shows Local Changes by default.
- Terminals opened from presets retain their preset names after Kuai restarts. The built-in OpenCode preset now uses the full interface.
- Added Release Notes and Report an Issue under Settings → About.

## 1.24.0

- Use ⌄ next to New Terminal to run Claude Code, Codex, OpenCode, Antigravity CLI, or a command you added. Choose the default command in Settings.
- Added Back and Forward buttons to the title bar. Alt+←, Alt+→, and the mouse side buttons also work.
- Added Open Workspace and Add to Workspace to the context menus on the Sessions, Repositories, and Hosts pages.
- Fixed a bug that prevented Kuai from starting if the settings file was corrupt or the directory specified on the command line did not exist.
- Kuai asks for confirmation before opening a program, script, or shortcut with the default app.
- Saved passwords are used only for the host and login method they were saved for. Private key passphrases are never sent as passwords.
- Kuai asks before downloading files larger than 200 MiB from a remote host. Previously downloaded files open immediately if they haven't changed.
- Background reconnection through a jump host no longer opens authentication prompts or keeps retrying after login is rejected.
- Fixed Ctrl+Shift+C sending Ctrl+C to a mouse-enabled program after you dragged to select text and clicked elsewhere.
- Kuai asks for confirmation before restarting to finish an update if any files have unsaved changes.
- Kuai reuses downloaded update installers after restarting. If an update to the unpacked version fails partway through, Kuai restores the previous state.
- On Linux, Kuai asks before restarting after installing a .deb update.
- On Linux, files deleted from the Files page go to the trash.
- On Linux, mapped folders support changing permissions and appending to files. Deleting an open file no longer interrupts the program using it.
- On Linux, reenter previously saved passwords and private key passphrases the next time you connect.
- Markdown previews display images from URLs and data: URLs.
- The terminal recognizes Windows paths and line-wrapped paths in Codex and OpenCode output.
- The Compare page header uses compact counts such as ↑5 ↓6 when space is tight.
- Changed the license to GPL-3.0 or later and added a License entry under Settings → About.

## 1.23.0

- Renamed the Terminal page to Sessions. It lists repositories on each host that aren't in a workspace and lets you add them from the context menu. Press Ctrl+Shift+N to choose any repository for a new terminal.
- Pause on a URL or file path in the terminal to see a dashed underline and a tooltip. Right-click it to open it on the Files page or in a browser, open it with the default app, or copy the path.
- Open web pages and SVG files from the Files page in a browser, including on remote hosts. Stylesheets, scripts, and images in the same directory load too.
- Preview Markdown on the Files page with the Preview toolbar button or Ctrl+Shift+V.
- Added Open with Default App to the Files page directory tree context menu. It also works for files on remote hosts.
- Kuai automatically reconnects in the background when a host disconnects or is unreachable. Repository pages and terminals reconnect when the host becomes available.
- Kuai automatically retries failed host connections a few times before reporting an error.
- In mouse-enabled programs such as opencode, the program handles copying when you drag to select text and press Ctrl+Shift+C. Quick clicks no longer register as drags.

## 1.22.0

- Added Linux .deb packages for Ubuntu and Debian and an AppImage, both with one-click updates. The system prompts for an administrator password when updating the .deb package.
- On Linux, added tray icon support for KDE and Ubuntu's GNOME with its built-in AppIndicator extension, along with Minimize to Tray and Close to Tray. On Wayland, Close to Tray minimizes the window instead.
- On Linux, map directories on a host to folders on this computer. Requires fuse3.
- On Linux, clicking a system notification or the tray icon, or launching Kuai again, brings the window to the foreground.
- On Linux, clicking the window's close button now asks for confirmation if terminal programs are still running. Mapped folders are removed when you sign out or quit Kuai.
- Removed Windows-specific labels such as File Explorer and Windows Credential Manager from the Linux UI. The English launch-at-startup option no longer mentions Windows.
- Terminal message markers appear only for messages still in scrollback. Earlier markers remain clickable even if the latest message isn't visible yet.

## 1.21.0

- Added a Linux build for x86_64 with glibc 2.35 or later, including Ubuntu 22.04 and Debian 12. Extract and run it, and Kuai adds itself to the app menu on first launch. It supports system notifications, launch at startup, system keyring storage for passwords and private key passphrases, and one-click updates. Tray icons and directory mapping aren't supported yet.
- Test Connection in host settings now runs step-by-step diagnostics and checks whether git and kuaid are installed on the host. It still saves no settings and installs nothing on the host.
- Diagnostics suggest switching keys or using password authentication only when login is rejected. Connection refusals, timeouts, and similar errors no longer trigger that suggestion.
- The workspace created on first launch is now named in the UI language. It appears as Default in English.

## 1.20.0

- Fixed a startup failure on fresh Windows installations that reported VCRUNTIME140.dll as missing. kuaid on Windows hosts no longer requires the VC++ runtime either.
- Added Recover Commits, which shows the reflog for HEAD and each branch, including resets and rebases run in the terminal. Select an entry to create a branch from it, or restore a branch deleted in Kuai under its original name.
- Before resetting, rebasing, force-pushing, deleting a branch, or editing pushed commits, Kuai explains which commits are affected, which have been pushed, and how to recover them. Kuai also warns when you commit on or leave a detached HEAD.
- If you can't connect to a host, click Diagnose… for step-by-step checks of ssh, the jump host, authentication, kuaid, and git and WinFsp on the host. Copy diagnostic information from Settings → About. Host addresses and usernames are hidden by default.
- On the first connection, Kuai shows the host key fingerprint and trusts the key only after you confirm it. If reconnection fails, Kuai shows why.
- Terminal output stops sooner on slow networks, and network stalls are detected within about 30 seconds. Writes to mapped directories fail immediately if the directory is read-only, permissions are missing, or the disk is full.
- The Files page filter finds files in nested repositories and ignored files in expanded folders. You can omit intermediate directories when filtering by path.
- Kuai explains how to install git or the OpenSSH client if either is missing. Long release notes scroll without pushing buttons out of the window.
- The uninstaller can also stop kuaid on this computer and delete %USERPROFILE%\.kuai. Both are left in place by default. Fixed text appearing as boxes in the Chinese installer on some systems.
- Ending a terminal now asks for confirmation even when a built-in PowerShell command such as Start-Sleep is running.

## 1.19.0

- Added a terminal scrollbar. The input area stays at the bottom while you browse scrollback. Typing leaves the view in place, and Enter returns you to the bottom.
- Markers on the left side of the terminal show messages you've sent. Hover to preview a message or click to jump to it. Multiline PowerShell statements count as one message.
- Ctrl-click a URL or file path in the terminal to open it. URLs open in the browser, repository files open at the indicated line on the Files page, and files on this computer outside the repository open with the default app. Relative paths are resolved from the directory shown in the prompt.
- In a terminal on a remote host, Alt+V works like Ctrl+V when the clipboard contains an image or file, so you can paste screenshots into programs such as Claude Code.
- Opening a terminal on a remote host shows its current screen immediately instead of loading from the oldest output. The cursor displays correctly the first time you switch to the terminal.
- Viewing the same terminal on two computers no longer causes repeated resizing. If several computers connect to the same host, upgrade all of them to this release for best results. Older versions can still use the terminal.
- Mouse-enabled terminal programs such as opencode now receive clicks and drags. Hold Shift to select text.
- On the Terminal page, click a repository in the sidebar to expand or collapse it, or double-click to open it. While you type in the terminal, only a thin line appears at the top of the view.
- Nested repository directories on the Files page now use a Git-marked folder icon instead of appearing grayed out.
- Fixed false output-stopped alerts after an idle terminal changed focus, false new-output indicators while typing or using PowerShell completion in scrollback, jumps to the bottom when using an input method in scrollback, incorrect message records when commands wrapped at the end of a line, missing terminal underlines, and brief UI freezes when opening files with the default app.

## 1.18.0

- Renamed Server to Host throughout the UI, documentation, and installer.
- Before ending or restarting a terminal, Kuai asks for confirmation and lists any programs still running, including background tasks with no visible activity.
- The Terminal page sidebar is grouped by workspace. Terminal icons show whether an AI assistant, another command, or just the shell is running.
- Removed terminal tabs. Open in Tab on the Terminal page is now Open Repository, which opens the terminal's repository on its Git page.
- Drag to resize the left sidebar on the Hosts, Workspace, and Terminal pages. Double-click to restore its default width.
- Kuai requires git 2.31 or later on this computer and on remote hosts. Older versions trigger an upgrade prompt.
- Pulling contacts the remote repository only once, and the download can be canceled.
- Kuai cancels history rewrites and deletions if the repository changes while the confirmation dialog is open. Changing a host address closes the old connection. Heavy terminal output no longer causes memory usage to keep growing, and mapped directory operations time out when the host is unresponsive.

## 1.17.0

- The title bar now has Servers, Terminal, and Workspace pages plus a single row of tabs. The tab row is shared across workspaces and includes repositories and terminals opened from anywhere.
- Added a Workspace page. Select a server and workspace to see branches and change counts for its repositories and nested repositories, and open them all at once.
- Replaced the Repositories page with the Servers page. The left pane lists this computer and each server, and the right pane shows the selected computer's status and repositories.
- Open a terminal in a tab to fill the window. Closing the tab leaves the terminal running.
- Mapped directories open files much faster on first access over slow networks. Reading large files no longer blocks other operations.
- Each computer appears only once even if configured through different servers, such as when this computer and a server are configured on each other.
- Tabs that don't fit move into ⌄ N. Click it to list all tabs.

## 1.16.2

- Fixed an issue where selecting a server in the Terminal page sidebar could leave its workspaces hidden.
- Ctrl+F now searches the current page, including the open file on the Files page or text in the merge editor, without switching to the Git page.
- While you're typing in a terminal on the Terminal page, it fills the available space and resizes with the window.

## 1.16.1

- The Terminal page sidebar lists terminals under each repository, where you can select, pin, or end them directly. Collapsed repositories show their terminal count.
- Pinned terminals appear first in their own repository's tab bar and no longer appear in other repositories' tab bars.
- Switch servers from the Terminal page sidebar to show only the selected server's workspaces. Pinned items stay in place.
- The workspace menu lists workspaces for one server at a time and lets you switch servers in place. Fixed missing workspaces on connected servers.
- Servers can connect automatically at startup, and the option is enabled by default. Servers that require a password don't prompt at startup.
- Added Test Connection to server settings to check whether you can log in before saving the settings.
- Moved Repositories and Terminal to the front of the title bar, with the workspace button next to the workspace tabs.
- While typing in a terminal, Ctrl+Shift+↑ ↓ switches terminals in sidebar order, including across repositories.

## 1.16.0

- The Terminal page now brings together terminals from repositories in all workspaces. The sidebar groups repositories by workspace and shows their terminal counts. The right pane shows tabs for the selected repository's terminals.
- Click the terminal view or press → to type directly on the Terminal page without opening the repository. Use Ctrl+Shift+↑ ↓ to switch terminals.
- Create, restart, or end terminals and send files to them directly from the Terminal page.
- Pin terminals and repositories to the top of the Terminal page. Pinned terminals also stay visible as tabs when you switch repositories.
- Kuai asks for confirmation before ending or restarting a running terminal.
- A repository's terminal view and the Terminal page stay in sync in real time. Terminals created, ended, or restarted elsewhere update immediately.
- The Repositories page shows the kuaid version on each computer.
- Fixed button tooltips covering the confirmation dialogs opened by those buttons.
- Fixed an occasional missed UI frame when sending or withdrawing a Windows notification.

## 1.15.0

- Added Compare to the sidebar to compare any two branches, tags, commits, or local changes and list the differing files and commits. You can also start a comparison from a commit or branch context menu.
- Ignore whitespace or search diffs with Ctrl+F. Image diffs show both versions for side-by-side, slider, or overlay comparison.
- Switch the file list to a collapsible directory tree, filter by name, and hide untracked files in Local Changes.
- Search commits by file path or changed content. The list marks commits to push or pull with ↑ ↓. Ctrl+0 returns to HEAD, and Ctrl+C copies the commit hash.
- Added Terminal to the title bar (Ctrl+Shift+A). It lists terminals across all workspaces and lets you view them without switching workspaces. Kuai alerts you when terminal output stops and sends a Windows notification if it's in the background. You can turn off notifications in Settings.
- Add a message when creating a tag to make it an annotated tag. You can also stash only the selected files.
- Fixed an issue in the installed version where programs such as cargo and node couldn't enter directory junctions from the terminal.
- Fixed the position of the input method candidate window when running Claude Code in the terminal.
- Fixed overlapping terminal text after characters such as 「」 and 【】.

## 1.14.0

- Workspace and repository lists are stored on the computers they belong to. Connect to a server to use its workspaces directly. Changes sync across computers in real time.
- If a server's workspace includes repositories on other servers, Kuai reaches them through that server without additional setup on this computer.
- Fixed mouse wheel and touchpad scrolling in mouse-enabled terminal programs such as Claude Code. Hold Shift while scrolling to browse terminal scrollback.
- Fixed the taskbar button sending the window to the tray when Minimize to Tray was enabled.
- Name directories mapped to drive letters. File Explorer displays them as Name (K:).
- Open Repository lets you select multiple repositories at once. Server cards in All Repositories are collapsed by default.
- Existing repository lists and workspaces migrate automatically when you upgrade from an older version.
- Shortened UI text throughout the app.

## 1.13.0

- Map a server directory to a drive letter or folder on this computer. Use local apps such as File Explorer or an editor to view and edit its files directly.
- Add directory mappings in server settings or from a server card on the Repositories page. Mappings can connect automatically or be read-only. They work only while Kuai is running and require WinFsp, which Kuai can install if needed.
- The repository list, Files page, and status bar show the path on this computer that corresponds to the server path. Copy it or open it in File Explorer.
- Added Worktrees to the sidebar. It lists all worktrees for the repository, including those created by Claude Code or Codex, and lets you create, open, remove, or prune them.
- The sidebar marks branches checked out in another worktree. Double-click to open that worktree. Added Check Out in New Worktree… to the branch context menu.
- The Terminal page no longer starts a terminal automatically. Click Open Terminal when needed.

## 1.12.0

- When a repository contains other repositories, such as a project with a separate repository for each plugin, the sidebar adds Nested Repositories. It lists each nested repository's branch, change count, differences from upstream, and latest commits, with options to filter, fetch all, or pull all.
- Click a nested repository to open it in the same tab. Git, Terminal, and Files switch to that repository. Use Back at the top of the sidebar or Alt+← to return to the overview.
- Added Clean Up next to Branches. It lists local branches whose upstream branches were deleted and preselects those already merged into remote branches. Confirm to delete the selected branches together.
- Branches whose upstream branches were deleted now have dimmed names and an icon instead of red text.
- Collapse the card for this computer or any server independently in All Repositories.
- When opening a repository on a server, Kuai starts in the last-used directory. Set a starting directory when adding or editing a server.
- The Rename Repository dialog shows the repository path and lets you copy it with one click.
- Kuai retries failed update checks within a few minutes. It also checks when you launch it again or restore the window from the tray.

## 1.11.0

- Added support for Windows servers with OpenSSH Server enabled. Open their repositories and use Terminal and Files. Kuai detects the operating system and installs kuaid on connection.
- Terminals on this computer keep running when you quit or update Kuai. Reopen the repository's Terminal page to reconnect. Kuai no longer prompts about terminals on this computer when you quit.
- Kuai shows the same terminals whether you're using it directly on a Windows computer or connecting to that computer from elsewhere.
- Fixed lagging hover highlights in the Files page directory tree, Git sidebar, and terminal list.
- File paths sent to a terminal on a Windows server are quoted using Windows rules.

## 1.10.0

- Added a Files page (Ctrl+Shift+E) to each repository. The directory tree is on the left, and you can view and edit files on the right. Press Ctrl+S to save.
- Create, rename, delete, upload, and download files from the Files page. This also works for repositories on servers without separate SFTP setup.
- Images display directly on the Files page. Open PDFs, Word and Excel files, videos, and other files with the default app, or download them.
- When adding a server, connect through another configured server as a jump host. Multiple hops are supported, and Kuai installs nothing on the jump hosts.
- Under Settings → Terminal, adjust the font, font size, line height, cursor, scrollback line count, copy on selection, and right-click behavior. The settings include a preview, and changes apply immediately.
- The terminal passes all keystrokes to the running program except for a few Kuai shortcuts. Fixed Tab and Shift+Tab moving focus in the UI.
- Fixed gaps between block and box-drawing characters in the terminal, including Claude Code icons and table borders.
- New installations default to dark mode. Existing settings are preserved.

## 1.9.0

- Kuai now runs as a single instance. The running instance handles subsequent launches and directories opened from the command line.
- Kuai now offers to initialize a Git repository when you open a directory outside one. Selecting a subdirectory of a repository opens the repository root.
- Terminals on this computer keep running after you close their tabs. Reopen the repository’s Terminals page to reconnect.
- Kuai now asks before quitting if terminals are running on this computer. If the tray is enabled, you can minimize to it instead.
- Collapse the sidebar to a column of icons with Ctrl+Shift+B. Change and terminal counts stay visible, and branches, remotes, tags, and stashes are available from pop-up lists.
- Fixed the tray icon remaining after Kuai quit.

## 1.8.1

- Standardized the UI wording in a formal style, shortened prompts and error messages, and updated the English UI to match.
- Updated the wording of server-side kuaid error messages, the installer, and the usage instructions to match.

## 1.8.0

- Open-sourced Kuai under your choice of the MIT or Apache-2.0 license. The source code is hosted on GitHub.
- Added an installer that needs no administrator privileges, adds a Start menu entry, and supports uninstalling from Settings → Apps. The portable archive is still available.
- Added update checks and one-click updates. When a new version is available, click the notice to the left of the title bar gear to see what’s new and update. You can also check under Settings → About.
- Downloads must pass SHA-256 verification before installation. Kuai replaces the files on restart without interrupting terminals on the server.
- New versions of Kuai automatically update kuaid on the server when they connect.
