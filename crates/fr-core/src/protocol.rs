//! 客户端和服务器上的 kuaid 之间的通信协议。
//!
//! 每条消息是一行 JSON；带大块数据时（git 的输出、写给 git 的标准输入、终端的输出），
//! 在 JSON 的 `bytes` 字段写明长度，紧跟在这一行后面发原始字节。
//! 控制消息保持能直接用眼睛看，大块数据也不用为 JSON 转义多付体积。
//!
//! 协议只加不改：kuaid 常驻在服务器上，可能比连上来的客户端新，新的 kuaid 要认得旧客户端。
//!
//! 方法：
//! - `hello`：握手，参数 `{protocol}`（客户端的协议版本），返回 [`Hello`]。
//! - `ping`：测往返延迟。
//! - `git`：参数 `{repo, args, stream, progress}`，请求带的字节作为 git 的标准输入。
//!   不流式时一条响应：`result` 是 [`GitResult`]，后面跟全部标准输出；
//!   流式时先来若干条 `chunk: true` 的消息（每条带一块标准输出），最后一条带 `result`。
//!   `progress` 为真时标准错误也一块块发回来（`chunk: true, err: true`），拿来显示推拉的进度。
//! - `watch`：参数 `{repo}`，监听仓库的变化。每次有变化回一条 `chunk: true` 的空消息，
//!   直到被 `cancel`；装不上监听时回一条带 `error` 的响应。
//! - `cancel`：参数 `{id}`，杀掉那个请求的 git 进程、停掉那个监听，或者从那个终端上断开
//!   （终端里的程序接着跑）。不回响应。
//! - `answer`：参数 `{id, answer}`，回答 kuaid 发来的密码请求，`answer` 为空表示取消。不回响应。
//! - `list_dir`：参数 `{path}`，返回 [`DirListing`]。`path` 为空或 `~` 表示主目录。
//!
//! kuaid 也会主动问客户端：服务器上的 git 要密码时，发一条 `ask` 是提示文字的消息，
//! `id` 是 kuaid 自己编的号（和请求的编号无关），客户端弹窗让用户填，再用 `answer` 回答。
//!
//! 终端（协议 4 起）。终端会话开在 kuaid 里，客户端断开、退出以后里面的程序接着跑：
//! - `term_open`：参数 [`TermOpen`]。有同一个 `key` 的会话就接上它，没有就在 `cwd` 里开一个登录 shell。
//!   响应是一个流：第一条 `chunk: true`、`result` 是 [`TermOpened`]；接着是还原屏幕用的输出
//!   （接上已有会话时，分几段、各多长见 [`TermOpened::restore`]）和之后的输出，每条 `chunk: true`
//!   带一块原始字节；程序结束时最后一条
//!   `result` 是 [`TermExit`]。`cancel` 这个请求只是断开。
//! - `term_attach`：参数 `{term, cols, rows}`，接上指定的会话，响应同上。带 `watch: true`（协议 11 起）
//!   是只看：不改会话的大小，先收到按会话现在的大小还原的屏幕；看的人不往里写任何东西（包括终端
//!   自己回答程序的话），程序结束时会话也不因为它看过就忘掉。
//! - `term_input`：参数 `{term}`，请求带的字节写给程序。不回响应。
//! - `term_resize`：参数 `{term, cols, rows}`。不回响应。
//! - `term_close`：参数 `{term}`，结束会话里的程序并忘掉这个会话。
//! - `term_list`：返回 `{terms: [TermInfo]}`。
//! - `term_watch`（协议 11 起）：订阅终端列表。先回一条 `chunk: true`、`result` 是 `{terms: [TermInfo]}`，
//!   之后列表有变化（开了、结束了、标题或最后一行变了、有输出变成没输出）时再回一条；有终端正在
//!   输出时每隔几秒也回一条，客户端靠 [`TermInfo::idle_ms`] 知道它还在输出。`cancel` 这个请求就不订阅了。
//!   协议 14 起里面在跑的程序变了（[`TermInfo::programs`]）也推。
//! - `term_programs`（协议 13 起）：参数 `{term}`，返回 `{programs: [名字]}`：会话里除了 shell 还有哪些
//!   程序在跑（Linux 上是前台那一组，Windows 上是 shell 起的子进程，cmd、npx 这类开路的看它起的），
//!   查不到名字的是空串；node 运行的是 npm 装的命令时是命令名（`codex`）。shell 闲着、程序已经结束、
//!   没有这个会话时是空的。客户端结束、重启终端前用它决定要不要先问一句。
//! - 发出去的消息（协议 16 起，终端左边的刻度用）：kuaid 在 `term_input` 只是一个回车时，从屏幕上的
//!   输入区读出这条消息记下来（[`crate::term_text::message`]），每个会话最多 [`TERM_MARKS`] 条，只在
//!   内存里。终端流里 `chunk: true`、`result` 是 [`TermMarks`] 的一条就是这个会话现在记着的全部：
//!   接上时紧跟在 [`TermOpened`] 后面发一次（有的话），之后每记下一条给接着的客户端都再发一次。
//!
//! 归档（协议 24 起，见 [`ARCHIVE_SINCE`]）。会话结束时留下最后的画面，能翻看，Claude Code、Codex 能接着
//! 对话。存在主机上（`~/.kuai/archive/`），每个目录最多 [`ARCHIVE_KEEP`] 条，多了删最旧的：
//! - 什么时候归档：`term_archive`；程序自己退出、被结束；常驻进程停止，或者意外退出后下次启动时
//!   （按最后一次存下的画面）。`term_close` 和定时任务的终端不归档；没输入过、没跑过 AI 程序的不留。
//! - `term_archive`：参数 `{term, name}`（`name` 是客户端起的名字，可以空），存下再结束它，返回
//!   [`Archived`]。
//! - `archive_watch`：订阅。先回一条 `chunk: true`、`result` 是 `{archives: [Archived]}`，之后有变化再回
//!   整份，直到被 `cancel`。
//! - `archive_view`：参数 `{id}`，终端流，和只看的 `term_attach` 一样：[`TermOpened`]（`term` 是
//!   [`ARCHIVE_TERM`] 加编号）、存下的画面、[`TermExit`]。
//! - `archive_delete`、`archive_rename`：参数 `{id}`、`{id, name}`，返回 `{}`。
//!
//! 对话会话（协议 25 起，见 [`crate::agent`]）。kuaid 直接驱动 Claude Code、Codex、OpenCode，会话和
//! 终端列在同一份列表里（`term_list`、`term_watch` 的 [`TermInfo::agent`]），编号以 `a` 开头：
//! - `agent_open`：参数 [`crate::agent::Open`]，返回 [`crate::agent::Opened`]。
//! - `agent_watch`：参数 `{id}`，订阅。每条 `chunk: true`、`result` 是 `{events: [Event]}`，第一条里是
//!   整份（[`crate::agent::Event::Snapshot`]），直到被 `cancel`。
//! - `agent_send`：参数 [`crate::agent::Send`]；`agent_answer`：参数 [`crate::agent::Answer`]；
//!   `agent_set`：参数 [`crate::agent::Set`]；`agent_stop`（停下这一轮）：参数 `{id}`。都返回 `{}`。
//! - `agent_close`：参数 `{id, name}`，结束会话、存成归档（`name` 是客户端起的名字），返回
//!   [`Archived`]；没什么可存的（没说过话）返回 `{}`。
//! - `agent_image`：参数 `{id, image}`，返回 `{mime}`，后面跟图片的字节。
//! - `agent_history`：参数 [`crate::agent::HistoryAsk`]，返回 [`crate::agent::History`]。
//! - `agent_caps`：参数 [`crate::agent::CapsAsk`]，返回 [`crate::agent::Caps`]（新建会话页列模型用）。
//! - `agent_files`：参数 [`crate::agent::FilesAsk`]，返回 [`crate::agent::Files`]（`@` 菜单）。
//! - `agent_quota`（协议 28 起）：参数 [`crate::quota::QuotaAsk`]，返回 [`crate::quota::Quota`]
//!   （会话页左栏的订阅额度）。
//! - `term_close` 也能结束对话会话（不归档）。
//!
//! 传文件（协议 5 起）。往终端里发图片、文件用：终端那条路只能过文字，文件先传上来，
//! 客户端再把它在服务器上的路径贴进终端：
//! - `file_put`：参数 [`FilePut`]，请求带的字节是文件的下一块。第一块给文件名，kuaid 回一个
//!   `upload` 编号，之后的块带着它接着写；每块回一条 [`FilePutReply`]（已经收到多少）。
//!   `done` 的那一块写完后文件才放到位（`~/.kuai/drop/` 下，重名的换个名字），响应里带它的完整路径。
//!   `abort` 是不传了。客户端断开时没传完的自动删掉；传好的文件过几天由 kuaid 清掉。
//!
//! 仓库里的文件（协议 6 起，文件页用）。路径都相对仓库根、用 `/` 分隔，不能带 `..`，见 [`crate::files`]：
//! - `fs_list`：参数 `{repo, path}`，返回 `{entries: [FsEntry]}`：这一层的文件和目录，不含 `.git`。
//! - `fs_stat`：参数 `{repo, path}`，返回 [`FsStat`]；文件不在了不算出错，`exists` 为假。
//! - `fs_read`：参数 `{repo, path, offset, len}`，返回 [`FsStat`]，后面跟从 `offset` 起最多 `len` 字节
//!   （一次不超过 [`crate::files::READ_MAX`]）。下载大文件就是一段段读。
//! - `fs_write`：参数 [`FsWrite`]，请求带的字节是文件的全部内容，返回 [`FsWritten`]。先写临时文件再改名。
//!   `expect` 是打开时的修改时间和大小：磁盘上的已经不是这样了就不写，`conflict` 为真。
//! - `fs_mkdir`、`fs_remove`（目录连里面的一起，永久删除）：参数 `{repo, path}`。
//! - `fs_rename`：参数 `{repo, path, to}`，`to` 已经有了就失败。
//! - `file_put` 带上 `repo`、`path` 就是往仓库里传文件：没传完的放在目标旁边，传完才改成正式的名字。
//!
//! 子仓库（协议 8 起）：
//! - `fs_repos`：参数 `{repo}`，返回 [`SubRepos`]：仓库目录里面还有哪些仓库，见 [`crate::files::find_repos`]。
//!
//! 把目录映射到本机（协议 9 起，见 `fr-mount`）。映射出来的盘要按偏移读写、要看得到 `.git`，
//! 文件页那几个方法不够用，加了这些；路径的规矩和上面一样：
//! - `fs_list` 可以带 `all: true`：`.git` 也列。
//! - `fs_pwrite`：参数 `{repo, path, offset, create}`，请求带的字节写到 `offset` 那里（文件不够长就接长），
//!   返回 [`FsStat`]。`create` 为真时文件不在就新建，否则文件不在是出错。
//! - `fs_resize`：参数 `{repo, path, size, new}`，把文件截短或接长到 `size`，返回 [`FsStat`]。
//!   `new` 为真是新建一个文件：已经有了就失败。
//! - `fs_touch`：参数 `{repo, path, mtime}`，改修改时间（1970 年起的毫秒数），返回 [`FsStat`]。
//! - `fs_space`：参数 `{repo}`，返回 [`FsSpace`]：所在的盘一共多大、还剩多少。
//! - `fs_rename` 可以带 `replace: true`：`to` 已经有文件就盖掉（目录不盖）。
//! - `fs_remove` 可以带 `shallow: true`：只删文件和空目录，目录里有东西就失败。
//!
//! 仓库列表和工作区（协议 10 起）。每台电脑的由它的 kuaid 保存，格式和改法见 [`crate::store`]：
//! - `state_get`：返回 [`crate::store::Store`]。
//! - `state_watch`：订阅。先回一条 `chunk: true`、`result` 是现在的整份，之后每次有改动（哪个客户端改的
//!   都算）再回一条整份，直到被 `cancel`。
//! - `state_apply`：参数 `{ops: [Op]}`，依次执行，返回改完的整份。有一个做不了就都不算，回 `error`。
//!
//! 经这台电脑连它配置的服务器（协议 10 起）。工作区里有这台电脑配置的服务器上的仓库时，连上来的
//! 客户端不用自己配置那台服务器，由 kuaid 起 ssh 连过去，标准输入输出经这条连接转：
//! - `relay_open`：参数 `{server, command}`，`server` 是 `Store::servers` 里的 id，`command` 在那台
//!   服务器上执行。登录方式、跳板机照这台电脑的配置；要密码时发 `ask` 问这个客户端。
//!   响应是一个流：ssh 的标准输出每块一条 `chunk: true`，标准错误每块一条 `chunk: true, err: true`，
//!   ssh 结束时最后一条 `result` 是 `{code}`（退出码，被杀掉时为空）。`cancel` 结束 ssh。
//! - `relay_input`：参数 `{relay, eof}`，`relay` 是 `relay_open` 的请求编号，请求带的字节写进 ssh 的
//!   标准输入；`eof` 为真时写完关掉标准输入。不回响应。
//!
//! SSH（协议 27 起，见 [`SSH_SINCE`]）。主机、分组、快捷命令存在 [`crate::store::Store`] 里，用
//! `state_apply` 改；连接由这台电脑的 kuaid 用系统的 ssh 发起：
//! - `ssh_open`：参数 [`SshOpen`]。有同一个 `key` 的会话就接上，没有就起 `ssh -t` 连 `host`（登录方式、
//!   跳板机照它的设置和分组的默认值，分组没填的逐级沿用上级）。响应是和 `term_open` 一样的终端流，之后照常用 `term_input`、
//!   `term_resize`、`term_close`、`term_attach`。流里 `chunk: true`、`result` 是 `{ssh: SshBrief}` 的一条
//!   是连到哪一步了（接上时一次，之后每变一次）；最后的 [`TermExit`] 带 `reason`（ssh 最后报的错）。
//!   要密码、口令时先用存着的（请求里带的，没带就用 `ssh_secret` 存的），不对、没存、要确认主机密钥时
//!   发 `ask` 问这个客户端。终端列表里这些会话带 [`TermInfo::ssh`]，只发给 27 以上的客户端。
//! - `ssh_secret`：参数 `{host, secret}`，存下这台主机的密码或私钥口令（`secret` 为 null 是删掉），
//!   存在这台电脑上只有当前用户能读的文件里。返回 `{hosts: [id]}`：现在存着密码的主机。
//! - `ssh_secrets`：返回 `{hosts: [id]}`。
//! - 密钥：`ssh_keys` 返回 `{keys: [SshKey]}`，这台电脑 `~/.ssh` 里的私钥。`ssh_key_new`（参数
//!   [`SshKeyAsk`]：`name`、`kind`、`passphrase`）用 ssh-keygen 生成一对；`ssh_key_import`（`name`、
//!   `public`，私钥的内容跟在请求后面）存进 `~/.ssh`，重名的在名字后面加序号；都返回新的 `{keys}`。
//!   `ssh_key_install`（`name`、`host`、`secrets`）登录到主机 `host`（同 `ssh_open`），把公钥加进它的
//!   `~/.ssh/authorized_keys`（已有的不重复加），返回 `{}`。
//! - 导入：`ssh_config` 返回 `{hosts: [SshConfigHost]}`，这台电脑 `~/.ssh/config`（连同 `Include` 的
//!   文件）里写的主机别名。
//! - 端口转发（[`crate::store::Forward`]，用 `state_apply` 增删改）：`ssh_forward_set`（参数
//!   [`ForwardAsk`]）开、关一条，记进 [`crate::store::Forward::on`]，返回新的整份状态；开着的由这台电脑的 kuaid 起
//!   `ssh -N` 一直开着（启动时也起，断了自己重连），要密码时问发这个请求的客户端。`ssh_forwards` 返回
//!   `{states: [ForwardState]}`：开着的各条连上没有、没连上的原因。监听在客户端的
//!   （[`crate::store::Forward::client`]）：`ssh_forward_open`（参数 [`ForwardAsk`]）在这台起到主机的
//!   那一段，监听这台的一个空闲端口，开起来了回一条 `chunk: true`、`result` 是 `{port}`，ssh 结束时
//!   流结束；`cancel` 停下。
//! - 文件：`sftp_list`（返回 [`SftpListing`]）、`sftp_stat`（`{entry}`，不存在是 null）、`sftp_mkdir`、
//!   `sftp_remove`（目录连同里面的全部内容）、`sftp_rename`、`sftp_chmod`，参数 [`SftpAsk`]。`host` 是主机
//!   的 id：这台电脑的 kuaid 起 `ssh -s … sftp` 连过去（登录同 `ssh_open`），连接留着复用；省略 `host` 是
//!   这台电脑自己的文件。`sftp_copy`：参数 [`SftpCopy`]，在两处之间传一个文件或整个目录，由这台电脑的
//!   kuaid 直接传；流里 `chunk: true`、`result` 是 [`SftpProgress`]，最后的 `result` 是 `{files, bytes}`，
//!   `cancel` 停下（传了一半的文件删掉）。
//! - 两头不在同一个 kuaid 这边的（这台电脑的文件传到另一台电脑保存的主机上），客户端在中间一块块传：
//!   `sftp_open`（参数 [`SftpAsk`]，`write` 是新建来写）返回 `{handle, entry}`（读的有 `entry`：大小、
//!   修改时间、权限）；`sftp_read`（参数 [`SftpHandle`]）接着读一块，数据跟在后面，空的是读完了；
//!   `sftp_write` 接着写跟在后面的一块；`sftp_close` 关上，写的照 `from` 设修改时间和权限，没给 `from`
//!   是没传完，写了一半的删掉。客户端断开时没关的都当没传完。
//!
//! 定时任务（协议 18 起，格式见 [`crate::tasks`]）。存在主机上，到点由 kuaid 按主机的本地时间运行，
//! 没有客户端连着也照常运行：
//! - `task_get`：返回 [`crate::tasks::TaskFile`]（任务、运行记录，`clock` 是主机现在的钟）。
//! - `task_watch`：订阅。先回一条 `chunk: true`、`result` 是现在的整份，之后每次有改动（改了任务、
//!   开始或结束一次运行、会话的最后一行变了）再回一条整份，直到被 `cancel`。
//! - `task_apply`：参数 `{ops: [TaskOp]}`，依次执行，返回改完的整份。有一个做不了就都不算，回 `error`。
//!   协议 19 起有 `detach`：一次运行的会话转成普通会话，会话不结束，运行记成结束。
//! - `task_run`：参数 `{id}`，立即运行一次，返回这次的 [`crate::tasks::Run`]（跳过、启动失败时
//!   `outcome` 写着，不回 `error`）。
//! - `task_screen`：参数 `{run}`，返回 `{}`，后面跟着这次运行结束时存下的画面（还原屏幕用的输出）。
//! - `term_close` 结束的是定时任务开出来的终端时，先存下画面，工作树里没有改动的连同分支删除。
//! - `task_models`（协议 21 起）：参数 [`crate::tasks::ModelAsk`]，返回 [`crate::tasks::ModelList`]：
//!   所选程序在这台主机上能用的模型（Codex 读它记下的，OpenCode、Antigravity CLI 运行 `models`，
//!   读到的存 10 分钟，`refresh` 时重新读）。读不到回 `error`。
//! - `task_trust`（协议 21 起）：参数 [`crate::tasks::TrustAsk`]，返回 [`crate::tasks::TrustState`]：
//!   所选程序信任了运行的目录没有，`grant` 时没信任就写进它自己记信任的地方。
//! - `session_dir`（协议 22 起）：参数 [`crate::tasks::SessionDirAsk`]，返回
//!   [`crate::tasks::SessionDir`]：给一个不绑仓库的会话新建目录（`~/.kuai/sessions/<名字>`），要运行的
//!   程序会问信任的就替它信任。会话照常用 `term_open` 开在这个目录里，键也按它算。
//!
//! 常驻进程本身（协议 18 起，主机页「常驻进程」一栏用）：
//! - `daemon_status`：返回 [`DaemonStatus`]：运行了多久、时区、开机时启动开没开、几个定时任务。
//! - `autostart_set`：参数 `{enabled}`，打开或关掉开机时启动（Linux 写 crontab，Windows 写 Run 键），
//!   返回 [`DaemonStatus`]。设不了时回 `error`。
//! - 重启用 `shutdown`：常驻进程退出后客户端重连，转接程序拉起新的。
//!
//! 给 ssh 转接程序（`kuaid --connect`）和运维用的：
//! - `info`：返回 [`DaemonInfo`]。
//! - `bridge`：参数 `{auth_sock}`，转接程序报告这条 ssh 连接转发过来的 ssh-agent 套接字。不回响应。
//! - `upgrade`：参数 `{exe}`，常驻进程原地换成这个程序，终端会话带过去。成功时不回响应，连接直接断开。
//! - `shutdown`：结束所有终端会话并退出。

use crate::i18n::tr;
use crate::tf;
use std::io::{self, BufRead, Read, Write};

use anyhow::{Context as _, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 协议版本，握手时交换。服务器上的 kuaid 不能比客户端旧（连接时会原地升级），可以比客户端新。
///
/// 7：kuaid 有了 Windows 版；`term_open` 可以带 `shell`。
/// 8：`fs_repos`，找仓库目录里面的仓库。
/// 9：把目录映射到本机用的 `fs_pwrite`、`fs_resize`、`fs_touch`、`fs_space`，和几个方法多出来的选项。
/// 10：kuaid 保存仓库列表和工作区（`state_get`、`state_watch`、`state_apply`），经它连它配置的服务器
/// （`relay_open`、`relay_input`）。
/// 11：`term_watch` 订阅终端列表；`term_attach` 可以只看（`watch`）；[`TermInfo`] 多了 `idle_ms`、`last`。
/// 12：[`Hello`] 多了 `machine`（这台电脑的标识，见 [`crate::store::machine_id`]）。
/// 13：`term_programs`，终端里除了 shell 还有哪些程序在跑。
/// 14：[`TermInfo`] 多了 `programs`，终端列表里就带着各个终端在跑的程序（会话页、仓库终端页侧栏的图标用）。
/// 15：`fs_read` 可以带 `whole`：文件比它大时不读内容，只回文件的情况（文件页打开太大的文件时
/// 不白传一块）；`fs_sync`，把文件刷到主机的磁盘上（映射盘上的程序要求刷盘时）。
/// 16：终端流里带上发出去的消息（[`TermMarks`]）；[`TermOpened`] 多了 `restore`（还原屏幕的输出分几段、
/// 各多长），往回翻的记录多时先发只有屏幕的一段。这两样 kuaid 只给握手时说自己是 16 以上的客户端
/// （见 [`TERM_MARKS_SINCE`]）。
/// 17：`fs_list`、`fs_stat`、`fs_read` 可以带 `confine`：跟着符号链接走到底还在仓库里、不在 `.git`
/// 里的才给，`fs_read` 只读普通文件（本机网页服务、Markdown 预览用，见 `files::confined`）。旧的
/// kuaid 不认这一项、照常跟着链接读，所以要升到 17。`relay_open` 可以带 `quiet`（不许问人时不弹框）。
/// 映射到本机的盘（Linux 上的 FUSE）要的：文件的权限位（[`FsStat::mode`]）、`fs_chmod`；`fs_pwrite`
/// 可以带 `append`（在主机上追加到末尾），同一个文件的 `fs_pwrite` 按收到的先后做；`fs_remove` 可以带
/// `kind`（只删这一种，`file` 或 `dir`）；`fs_rename` 带 `replace` 时目录可以盖空目录。
/// 18：定时任务（`task_get`、`task_watch`、`task_apply`、`task_run`、`task_screen`）；常驻进程的情况
/// 和开机时启动（`daemon_status`、`autostart_set`）。
/// 19：`task_apply` 认 [`crate::tasks::TaskOp::Detach`]（把一次运行的会话转成普通会话）；任务多了
/// `custom`（命令是自定义的），运行记录多了 `detached`。旧的 kuaid 不认 `detach`，存任务时也会丢掉
/// `custom`。终端列表多了 [`TermInfo::work_ms`]（多久没干活了，见 [`WORK_SINCE`]）。
/// 20：对话视图（`chat_watch`、`chat_image`，读终端里 Claude Code 的会话记录）。25 起去掉了，换成对话
/// 会话。
/// 21：定时任务可以不选仓库，在任务自己的目录里运行（[`crate::tasks::Task::dir`]）；保存时替程序
/// 信任运行的目录（[`crate::tasks::Task::trust`]）；`task_models` 读主机上的模型列表，`task_trust`
/// 查、写程序的信任。见 [`TASK_DIR_SINCE`]。
///
/// 22：`session_dir`，给不绑仓库的会话建目录（[`SESSION_DIR`]）。见 [`SESSION_DIR_SINCE`]。
/// 23：`term_open` 多了 [`TermOpen::launch`]，新开的会话里由 kuaid 输入命令和第一句话。见
/// [`TERM_LAUNCH_SINCE`]。
/// 24：归档（`term_archive`、`archive_watch`、`archive_view`、`archive_delete`、`archive_rename`）。见
/// [`ARCHIVE_SINCE`]。
/// 25：对话会话（`agent_*`，见 [`crate::agent`]）；终端列表里带着它们（[`TermInfo::agent`]）。见
/// [`crate::agent::AGENT_SINCE`]。
/// 26：新建终端的预设存在主机上（[`crate::store::Store::presets`]，`state_apply` 多了
/// `set_presets`、`merge_presets` 两个动作）。见 [`PRESETS_SINCE`]。
/// 27：SSH（`ssh_open`、`ssh_secret`、`ssh_secrets`）；[`crate::store::Store`] 多了 SSH 页的主机、分组、
/// 快捷命令和改它们的动作；终端列表里带着 SSH 会话（[`TermInfo::ssh`]）。见 [`SSH_SINCE`]。
/// 28：`agent_quota`，各个订阅的额度（[`crate::quota`]）。见 [`crate::quota::QUOTA_SINCE`]。
/// 29：SSH 页的分组可以有上级（[`crate::store::Group::parent`]）。见 [`SSH_TREE_SINCE`]。
///
/// 客户端握手（`hello`）时带上自己的 `protocol`，kuaid 按它决定发不发新加的东西：kuaid 可以比客户端
/// 新（另一台电脑上更新的 Kuai 换上的），旧客户端认不得的不能发给它。
pub const PROTOCOL_VERSION: u32 = 29;

/// kuaid 的协议从这一版起保存预设。更旧的 kuaid 不认这两个动作（整串 `state_apply` 报错），存盘时
/// 还会把文件里的预设丢掉：客户端对它不发，照旧用内置的预设、不能改。
pub const PRESETS_SINCE: u32 = 26;

/// kuaid 的协议从这一版起有 SSH 页的东西。更旧的 kuaid 不认那些方法和改动，客户端不显示 SSH 页。
/// 客户端的协议从这一版起，kuaid 才在终端列表里发 SSH 会话。
pub const SSH_SINCE: u32 = 27;

/// kuaid 的协议从这一版起认分组的上级：更旧的 kuaid 存盘时丢掉它，客户端对它不显示「上级分组」
/// 「新建子分组」。客户端的协议比这一版旧时，kuaid 替它改的分组留在原来的上级下（旧客户端发来的
/// 分组不带上级）。
pub const SSH_TREE_SINCE: u32 = 29;

/// SSH 会话的名字（[`SshOpen::key`]）以它开头，后面是主机的 id 和序号：`ssh/<主机>/<序号>`。
pub const SSH_KEY: &str = "ssh/";

/// kuaid 的协议从这一版起有归档。更旧的 kuaid 回「未知方法」，客户端不列归档、不显示「归档」。
pub const ARCHIVE_SINCE: u32 = 24;

/// 归档的会话在终端流（`archive_view`）里的编号：这个前缀加归档的编号。
pub const ARCHIVE_TERM: &str = "archive:";

/// 每个目录最多留这么多条归档。
pub const ARCHIVE_KEEP: usize = 50;

/// kuaid 的协议从这一版起有 `session_dir`（不绑仓库的会话）。
pub const SESSION_DIR_SINCE: u32 = 22;

/// 从这一版起 `term_open` 认 [`TermOpen::launch`]（新建会话页写的第一句话）。旧的 kuaid 不认这一项，
/// 客户端对它照旧自己输入命令，第一句话不发。
pub const TERM_LAUNCH_SINCE: u32 = 23;

/// 不绑仓库的会话的目录都在 `~/.kuai` 下面的这个目录里；客户端按路径里有没有这一段认出它们
/// （[`is_session_dir`]）。
pub const SESSION_DIR: &str = "sessions";

/// 这个路径是不是不绑仓库的会话的目录（或者在它里面）：`…/.kuai/sessions/<名字>`。两种斜杠都认。
pub fn is_session_dir(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let marker = format!("/.kuai/{SESSION_DIR}/");
    path.split_once(marker.as_str())
        .is_some_and(|(_, name)| !name.trim_matches('/').is_empty())
}

/// kuaid 的协议从这一版起，定时任务可以不选仓库、替程序信任目录，有 `task_models`、`task_trust`。
/// 更旧的 kuaid 存任务时要仓库、会丢掉 `dir`、`trust`，客户端只许选仓库、不提示信任、不列主机上的
/// 模型。
pub const TASK_DIR_SINCE: u32 = 21;

/// kuaid 的协议从这一版起，终端列表带 [`TermInfo::work_ms`]：空着就是还没干过活。更旧的 kuaid 不带，
/// 客户端只能按 `idle_ms`（屏幕上的字随便变一下都算）来算。
pub const WORK_SINCE: u32 = 19;

/// 客户端的协议从这一版起，kuaid 才在终端流里发消息刻度（[`TermMarks`]）、分段还原屏幕
/// （[`TermOpened::restore`]）。更旧的客户端把终端流里带结果的消息都当成 [`TermOpened`]，收到刻度
/// 就报格式错误、断开这个终端；还原的输出给它一整份，和原来一样。
pub const TERM_MARKS_SINCE: u32 = 16;

/// 一个终端会话最多记这么多条发出去的消息，多了丢掉最早的。
pub const TERM_MARKS: usize = 200;

/// 一条消息后面跟多少字节的原始数据。
pub trait Frame {
    fn payload_len(&self) -> u64;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    /// 紧跟在这一行后面的原始字节数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    /// 流式请求的一块输出，后面还有消息
    #[serde(default, skip_serializing_if = "is_false")]
    pub chunk: bool,
    /// 这一块是标准错误（进度），不是标准输出
    #[serde(default, skip_serializing_if = "is_false")]
    pub err: bool,
    /// kuaid 问客户端要密码：提示文字。此时 `id` 是这次询问的编号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 紧跟在这一行后面的原始字节数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: u64,
}

impl Frame for Request {
    fn payload_len(&self) -> u64 {
        self.bytes
    }
}

impl Frame for Response {
    fn payload_len(&self) -> u64 {
        self.bytes
    }
}

/// `hello` 的结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub os: String,
    pub arch: String,
    /// `git --version` 的输出
    pub git: String,
    /// 主目录，浏览目录时从这里开始
    #[serde(default)]
    pub home: String,
    /// kuaid 装在哪个目录里（`<版本>-<程序内容的哈希>`）；不是装出来的（测试时直接启动）为空
    #[serde(default)]
    pub build: String,
    /// 是常驻进程：终端会话在客户端断开后还留着
    #[serde(default)]
    pub daemon: bool,
    /// 这台电脑的标识（[`crate::store::machine_id`]）：经不同的路连到的是不是同一台电脑，靠它认
    pub machine: String,
}

/// `info` 的结果：常驻进程现在的情况。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub protocol: u32,
    pub version: String,
    /// 同 [`Hello::build`]
    #[serde(default)]
    pub build: String,
    #[serde(default)]
    pub pid: u32,
    /// 现在有几个终端会话（含程序已经结束、还没人看过的）
    #[serde(default)]
    pub terms: usize,
    /// 现在连着几个客户端（含发这个请求的）
    #[serde(default)]
    pub clients: usize,
    /// 常驻进程在哪个登录会话里（只有 Windows 上报）：0 是没有桌面的那个，经 ssh 拉起的在这里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u32>,
    /// 常驻进程带着 Windows 的 Redirection Guard（只有 Windows 上报）：它起的终端进不了普通用户建的
    /// 目录联接和符号链接。带着它的 Kuai 拉起来的才会这样，换一个不带的 Kuai 来起就没有了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guarded: bool,
}

/// `daemon_status`、`autostart_set` 的结果（协议 18 起）：主机页「常驻进程」一栏要的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonStatus {
    #[serde(flatten)]
    pub info: DaemonInfo,
    /// 这个程序已经运行了多少秒（升级换了程序从头算）
    #[serde(default)]
    pub uptime: u64,
    /// 主机的钟和时区
    #[serde(default)]
    pub clock: crate::tasks::Clock,
    /// 开机时启动开没开；这台主机设不了时为空，原因在 `autostart_error`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub autostart_error: String,
    /// 启用的、按时运行的定时任务有几个
    #[serde(default)]
    pub tasks: usize,
    /// 定时任务开出来、还没结束的终端有几个（重启前的确认里说）
    #[serde(default)]
    pub task_terms: usize,
}

/// `term_open` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermOpen {
    /// 客户端起的名字（现在用仓库路径）：有同名的会话就接上，不另开
    #[serde(default)]
    pub key: String,
    /// 在哪个目录里开 shell
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    /// 开哪个 shell：程序和参数（协议 7 起）。空着由 kuaid 定：Linux 上是登录 shell，
    /// Windows 上是 sshd 配的默认 shell。只在新开会话时用，接上已有的会话时不管。
    /// 现在只有 Windows 上的 kuaid 认：本机的 Kuai 经它开终端时带上设置里选的 shell
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    /// 新开的会话里由 kuaid 替用户输入的命令和第一句话（协议 23 起，见 [`TermLaunch`]）。接上已有的
    /// 会话时不管
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<TermLaunch>,
}

/// 新开的会话里由 kuaid 输入的那一行（协议 23 起）：和定时任务一样，提示词经环境变量
/// [`crate::task::PROMPT_ENV`] 交给程序（认不出的程序等它起来以后粘贴），kuaid 知道开的是哪种
/// shell、提示符什么时候出来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermLaunch {
    pub launch: crate::task::Launch,
    /// 第一句话
    pub prompt: String,
}

/// 终端流的第一条消息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermOpened {
    /// 会话的编号，之后的 `term_input`、`term_resize`、`term_close` 用它
    pub term: String,
    /// 这次新开的；为假说明接上的是已有的会话
    #[serde(default)]
    pub created: bool,
    /// 接上已有的会话时，后面紧跟着的还原屏幕用的输出分几段、每段多少字节（协议 16 起）。往回翻的
    /// 记录多时是两段：先是只有屏幕的一段，再是从头重画（终端重置开头）、带上往回翻的记录的整份。
    /// 客户端一段收齐了才一起处理：远程的线路上整份要传一会儿，照着一块块画，看到的是从最早的记录
    /// 一路滚下来。旧的 kuaid 不给（空），客户端收到多少画多少
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restore: Vec<u64>,
}

/// 终端里发出去的一条消息（协议 16 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermMark {
    /// 消息的字（去掉了提示符）
    pub text: String,
    /// 什么时候发的：1970 年以来的毫秒
    pub at: u64,
}

/// 终端流里的一条：这个会话现在记着的全部消息，从早到晚（协议 16 起）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermMarks {
    pub marks: Vec<TermMark>,
}

/// 终端流的最后一条消息：程序结束了。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermExit {
    /// 退出码；被信号杀掉或者查不到时为空
    pub exit: Option<i32>,
    /// SSH 会话（协议 27 起）：ssh 最后报的错；正常退出的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `ssh_open` 的参数（协议 27 起）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshOpen {
    /// 主机的 id（[`crate::store::Store::server`]）
    pub host: String,
    /// 会话的名字（以 [`SSH_KEY`] 开头）：有同名的会话就接上，不另连
    #[serde(default)]
    pub key: String,
    pub cols: u16,
    pub rows: u16,
    /// 客户端自己存着的密码、私钥口令，按主机 id（目标和要经过的跳板机）。本机的 Kuai 从系统的凭据
    /// 管理器里取了带上；没带的用 `ssh_secret` 存的
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
    /// 登录后先进这个目录（没给用主机设置的初始目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// SSH 会话连到哪一步了（协议 27 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshBrief {
    /// 主机的 id
    pub host: String,
    /// 已经登录上了几台（跳板机和目标主机）
    #[serde(default)]
    pub stage: u32,
    /// 一共要登录几台
    #[serde(default)]
    pub hops: u32,
    /// 登录上了目标主机
    #[serde(default)]
    pub connected: bool,
    /// ssh 结束了、而且是出错结束的：它最后报的错
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 登录上目标主机的时刻（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// 正在把输出记到这个文件（发起连接的那台电脑上的路径，见 `ssh_record`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
}

/// `ssh_load` 的参数（协议 27 起，SSH 页的「负载」）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshLoadAsk {
    /// 主机的 id
    pub host: String,
    /// 同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// 主机的负载：`ssh_load` 隔几秒来一份。大小的单位是字节，读不到的是 0。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshLoad {
    /// CPU 占用的百分比；头一份没有（要两次读数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u32>,
    #[serde(default)]
    pub mem_total: u64,
    #[serde(default)]
    pub mem_used: u64,
    /// 根目录所在的那个分区
    #[serde(default)]
    pub disk_total: u64,
    #[serde(default)]
    pub disk_used: u64,
}

/// `~/.ssh/config` 里写的一台主机（协议 27 起，`ssh_config`，导入时列出来）。连接用别名，ssh 自己读
/// 设置；别的几项只给人看。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfigHost {
    pub alias: String,
    /// `HostName`；没写、和别名一样的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// 不是 22 的端口
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// `~/.ssh` 里的一把私钥（协议 27 起，SSH 页的「密钥」）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshKey {
    /// 文件名；主机的「私钥文件」里写 `~/.ssh/<name>`
    pub name: String,
    /// 类型（`ED25519`、`RSA 4096`）；认不出是空的
    #[serde(default)]
    pub kind: String,
    /// 指纹（`SHA256:…`）；认不出是空的
    #[serde(default)]
    pub fingerprint: String,
    /// 公钥那一行；没有 `.pub`、又取不出来的是空的
    #[serde(default)]
    pub public: String,
    /// 是 ssh 不指定私钥时自己会试的名字（`id_ed25519` 这些）
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
}

/// `ssh_key_new`、`ssh_key_import`、`ssh_key_install` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshKeyAsk {
    /// 密钥的文件名
    #[serde(default)]
    pub name: String,
    /// `ssh_key_new`：`ed25519`、`rsa`（4096 位）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// `ssh_key_new`：私钥口令，空的是不设
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    /// `ssh_key_import`：公钥那一行；没给就从私钥里取（设了口令的取不出来）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public: String,
    /// `ssh_key_install`：装到哪台主机
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// `ssh_key_install`：同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `ssh_forward_set`、`ssh_forward_open` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ForwardAsk {
    /// 哪一条（[`crate::store::Forward::id`]）
    pub id: String,
    /// `ssh_forward_set`：开还是关
    #[serde(default, skip_serializing_if = "is_false")]
    pub on: bool,
    /// 同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// 一条开着的端口转发现在怎么样（`ssh_forwards`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardState {
    pub id: String,
    /// 连上了、在转发；不然是正在连，或者没连上（看 `reason`）
    #[serde(default, skip_serializing_if = "is_false")]
    pub on: bool,
    /// 没连上、断了的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 哪台上的哪个路径（协议 27 起，SSH 页的「文件」）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    /// 主机的 id（[`crate::store::Store::server`]），由收到请求的 kuaid 连过去；省略是它所在的这台电脑
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 绝对路径，用 `/`；空的、`~` 开头的是主目录
    #[serde(default)]
    pub path: String,
}

/// `sftp_list`、`sftp_stat` 等的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpAsk {
    #[serde(flatten)]
    pub place: Place,
    /// `sftp_rename`：新的路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `sftp_rename`：目标已有文件时换掉它
    #[serde(default, skip_serializing_if = "is_false")]
    pub replace: bool,
    /// `sftp_chmod`：权限位
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    /// `sftp_open`：新建来写（已有的清空）；不给是读
    #[serde(default, skip_serializing_if = "is_false")]
    pub write: bool,
    /// 客户端自己存着的密码、私钥口令（同 [`SshOpen::secrets`]）；带过一次，这条连接上之后的请求接着用
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `sftp_read`、`sftp_write`、`sftp_close` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpHandle {
    /// `sftp_open` 给的
    pub handle: u64,
    /// `sftp_close` 写的那一头：来源的修改时间和权限
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SftpEntry>,
}

/// 目录里的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpEntry {
    pub name: String,
    /// 是目录（符号链接看它指向的）
    #[serde(default, skip_serializing_if = "is_false")]
    pub dir: bool,
    /// 是符号链接
    #[serde(default, skip_serializing_if = "is_false")]
    pub link: bool,
    #[serde(default)]
    pub size: u64,
    /// 修改时间，Unix 秒
    #[serde(default)]
    pub mtime: u64,
    /// 权限位（`0o755` 这种）；Windows 上是 0
    #[serde(default)]
    pub mode: u32,
}

/// `sftp_list` 的结果：目录在前，再按名字。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpListing {
    /// 规范化后的绝对路径
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub entries: Vec<SftpEntry>,
}

/// `sftp_copy` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpCopy {
    pub from: Place,
    /// 目标的完整路径（带名字）
    pub to: Place,
    /// 目标已有时：文件换掉，目录合并进去。不给就报错
    #[serde(default, skip_serializing_if = "is_false")]
    pub overwrite: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `sftp_copy` 传到哪了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpProgress {
    /// 传目录时：正在传的文件（相对那个目录）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// 已传的字节
    pub done: u64,
    /// 一共多少字节
    pub total: u64,
    /// 传完了几个文件
    #[serde(default)]
    pub files: u32,
}

/// `term_list` 里的一项。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermInfo {
    pub term: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub cwd: String,
    /// 程序自己设的标题
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cols: u16,
    #[serde(default)]
    pub rows: u16,
    /// 里面的程序还在跑
    #[serde(default)]
    pub alive: bool,
    /// 现在接着几个客户端
    #[serde(default)]
    pub attached: usize,
    /// 开了多久（秒）
    #[serde(default)]
    pub age: u64,
    /// 距最近一次输出多久了（毫秒，协议 11 起）。空着是不知道：旧版 kuaid，或者 kuaid 升级换程序后
    /// 还没有过输出。用毫秒：客户端拿它倒推「最近一次输出的时刻」，和「什么时候看过」比先后，
    /// 整秒的话差一两秒就比错了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_ms: Option<u64>,
    /// 距最近一次「干活」多久了（毫秒，协议 19 起，见 [`WORK_SINCE`]）：屏幕上的字连续变了几秒以上、
    /// 或者有人按过回车之后的变化才算；闲着时一下子的变化（Claude Code 检查更新时底栏闪一下、闲久了
    /// 加的提示）、Claude Code 自己压缩对话不算。客户端拿它算 AI 终端的运行中、静默、待查看和时间。
    /// 空着是还没干过活，或者 kuaid 比 19 旧（那样就按 `idle_ms` 算）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_ms: Option<u64>,
    /// 屏幕上最后一行有字的内容（协议 11 起），列表里给人看一眼用
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// 除了 shell 还有哪些程序在跑（协议 14 起，和 `term_programs` 一样；程序已经结束的是空的）。
    /// 空着是不知道（旧版 kuaid）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub programs: Option<Vec<String>>,
    /// 是对话会话（协议 25 起，见 [`crate::agent`]）：没有画面，`cols`、`rows` 是 0，`last` 是最近一段
    /// 回复的头一行。只发给握手时说自己是 25 以上的客户端
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<crate::agent::Brief>,
    /// 是一条 SSH 连接（协议 27 起）。只发给握手时说自己是 26 以上的客户端
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshBrief>,
}

/// 一条归档（协议 24 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archived {
    pub id: String,
    /// 原来的会话编号和名字（见 [`TermInfo`]）
    #[serde(default)]
    pub term: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub cwd: String,
    /// 客户端起的名字；空着用 `title`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 程序最后设的标题
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 认出的 AI 程序（`claude`、`codex` 这样的进程名）；没认出是空
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 能接着对话的会话号（Claude Code、Codex）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    /// 对话会话的（协议 25 起）：恢复时接着用存下的对话，`resume` 是程序那边的会话号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<crate::agent::Agent>,
    /// 开出来、结束的时刻（1970 年以来的秒数）
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub ended: u64,
    #[serde(default)]
    pub reason: ArchiveReason,
    /// 程序的退出码（[`ArchiveReason::Exited`] 时）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// 画面的大小
    #[serde(default)]
    pub cols: u16,
    #[serde(default)]
    pub rows: u16,
    /// 屏幕上最后一行有字的内容
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
}

/// 为什么归档。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveReason {
    /// 用户归档的（右键「归档」、关掉 AI 会话的标签页）
    #[default]
    Manual,
    /// 程序自己退出了、被结束了
    Exited,
    /// 常驻进程停止（重启、`kuaid --stop`）
    Stopped,
    /// 常驻进程意外退出，下次启动时按最后存下的补上
    Lost,
    /// 更新的 kuaid 加的
    #[serde(other)]
    Other,
}

/// `file_put` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilePut {
    /// 第一块：文件名（只看最后一段，不能指定目录）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 之后的块：第一块的响应里给的编号
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub upload: String,
    /// 这是最后一块
    #[serde(default, skip_serializing_if = "is_false")]
    pub done: bool,
    /// 不传了，删掉已经收到的
    #[serde(default, skip_serializing_if = "is_false")]
    pub abort: bool,
    /// 第一块：传到这个仓库里（协议 6 起）。为空就是放到 `~/.kuai/drop/` 下
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// 第一块：传到仓库里的哪个路径（相对仓库根，含文件名），此时不看 `name`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// 第一块：`path` 已经有文件时换掉它；为假就失败
    #[serde(default, skip_serializing_if = "is_false")]
    pub overwrite: bool,
}

/// `file_put` 每一块的响应。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilePutReply {
    pub upload: String,
    /// 已经收到多少字节
    #[serde(default)]
    pub received: u64,
    /// 传完了：文件在服务器上的完整路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `fs_list` 里的一项。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    /// 是目录（符号链接看它指向的）
    #[serde(default, skip_serializing_if = "is_false")]
    pub dir: bool,
    /// 是符号链接
    #[serde(default, skip_serializing_if = "is_false")]
    pub link: bool,
    /// 文件大小（字节）；目录为 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: u64,
    /// 修改时间：1970 年起的毫秒数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mtime: u64,
    /// 只读（和 [`FsStat::readonly`] 一样；旧的 kuaid 不给，当作可写）
    #[serde(default, skip_serializing_if = "is_false")]
    pub readonly: bool,
    /// 权限位（同 [`FsStat::mode`]）
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub mode: u32,
}

/// 一个文件现在的情况。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsStat {
    /// 为假：这个路径上什么都没有，其余几项没有意义
    #[serde(default)]
    pub exists: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dir: bool,
    #[serde(default)]
    pub size: u64,
    /// 修改时间：1970 年起的毫秒数
    #[serde(default)]
    pub mtime: u64,
    /// 只读（没有写权限）
    #[serde(default, skip_serializing_if = "is_false")]
    pub readonly: bool,
    /// 权限位（`st_mode & 0o7777`）：Linux 主机给（协议 17）；Windows 主机、旧的 kuaid 不给，0 是不知道
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub mode: u32,
}

/// `fs_space` 的结果：目录所在的盘的大小（字节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsSpace {
    pub total: u64,
    /// 当前用户还能用的
    pub free: u64,
}

/// `fs_write` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FsWrite {
    pub repo: String,
    pub path: String,
    /// 新建：已经有这个文件就失败；路径上缺的目录一起建
    #[serde(default, skip_serializing_if = "is_false")]
    pub create: bool,
    /// 打开时文件的样子：磁盘上的已经不是这样了就不写。为空是不管，直接换掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<FsExpect>,
}

/// 打开文件时记下的修改时间和大小，保存时拿来看别人有没有动过。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsExpect {
    pub mtime: u64,
    pub size: u64,
}

impl From<FsStat> for FsExpect {
    fn from(stat: FsStat) -> FsExpect {
        FsExpect {
            mtime: stat.mtime,
            size: stat.size,
        }
    }
}

/// `fs_write` 的结果。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FsWritten {
    /// 没写：磁盘上的文件和 `expect` 对不上（别的程序改过，或者删了）
    #[serde(default, skip_serializing_if = "is_false")]
    pub conflict: bool,
    /// 文件现在的情况（写成了是写完以后的，冲突了是磁盘上的）
    pub stat: FsStat,
}

/// `git` 方法的结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GitResult {
    /// 退出码；进程被杀掉时为空
    pub code: Option<i32>,
    #[serde(default)]
    pub stderr: String,
    /// git 运行了多久（毫秒）
    #[serde(default)]
    pub ms: u64,
}

/// `list_dir` 的结果：只列目录，不列文件，隐藏目录（以 `.` 开头）也不列。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DirListing {
    /// 规范化后的绝对路径
    pub path: String,
    pub parent: Option<String>,
    /// 这个目录本身是不是仓库
    #[serde(default)]
    pub repo: bool,
    pub entries: Vec<DirEntry>,
    /// 这个目录在哪个仓库里（往上找到的第一个有 `.git` 的目录，自己是仓库就是自己）；不在仓库里、
    /// 旧版 kuaid 不报的是 None。打开仓库的对话框按它说「将打开其根目录」
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    /// 下面有 `.git`
    #[serde(default)]
    pub repo: bool,
    /// 名字以 `.` 开头（只在要了隐藏目录时才列，见 `list_dir_with`）
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
}

/// `fs_repos` 的结果：仓库目录里面的仓库。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubRepos {
    /// 相对仓库根的路径，用 `/` 分隔，按名字排
    pub repos: Vec<String>,
    /// 目录太多、没找全
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 写一条消息：一行 JSON，后面跟原始字节。
pub fn write_message<W: Write, T: Serialize>(
    w: &mut W,
    header: &T,
    payload: &[u8],
) -> io::Result<()> {
    serde_json::to_writer(&mut *w, header)?;
    w.write_all(b"\n")?;
    w.write_all(payload)?;
    w.flush()
}

/// 一条消息 JSON 那一行最长多少。参数、结果都不大（git 的标准错误、主机列表这些）；坏数据、
/// 不带换行的字节不会让它一直涨。
const MAX_LINE: u64 = 64 << 20;
/// 附带的字节最多多少。大块本来就分块传（64 KiB～4 MiB 一块），整份的 git 输出也到不了这么大。
const MAX_PAYLOAD: u64 = 1 << 30;

/// 读一条消息和它附带的原始字节；对方正常关闭时返回 None。超过上限的当坏消息，调用方断开连接：
/// 原来按对方报的长度一次分配（报个 1 TiB 进程就因为分配失败退出了），读行也没有上限。
pub fn read_message<R: BufRead, T: DeserializeOwned + Frame>(
    r: &mut R,
) -> Result<Option<(T, Vec<u8>)>> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = r
            .by_ref()
            .take(MAX_LINE)
            .read_line(&mut line)
            .context(tr("读取消息失败"))?;
        if read == 0 {
            return Ok(None);
        }
        if read as u64 >= MAX_LINE && !line.ends_with('\n') {
            bail!(tr("消息过长"));
        }
        if !line.trim().is_empty() {
            break;
        }
    }
    let header: T = serde_json::from_str(&line).with_context(|| {
        let shown: String = line.trim().chars().take(200).collect();
        tf!("无法解析消息：{shown}", shown)
    })?;
    let len = header.payload_len();
    if len > MAX_PAYLOAD {
        bail!(tf!("消息附带的数据过大（{len} 字节）", len));
    }
    // 按收到的长，不按报的长一次分配：报得很大又不发的坏消息不占内存
    let mut payload = Vec::with_capacity(len.min(4 << 20) as usize);
    r.by_ref()
        .take(len)
        .read_to_end(&mut payload)
        .context(tr("读取消息附带的数据时连接中断"))?;
    if payload.len() as u64 != len {
        bail!(tr("读取消息附带的数据时连接中断"));
    }
    Ok(Some((header, payload)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 认出不绑仓库的会话的目录() {
        assert!(is_session_dir("/home/a/.kuai/sessions/20261201-2315"));
        assert!(is_session_dir("/home/a/.kuai/sessions/20261201-2315/sub"));
        assert!(is_session_dir(
            "C:\\Users\\a\\.kuai\\sessions\\20261201-2315"
        ));
        assert!(is_session_dir("c:/users/a/.kuai/sessions/x"));
        // 目录本身、别的目录不算
        assert!(!is_session_dir("/home/a/.kuai/sessions"));
        assert!(!is_session_dir("/home/a/.kuai/sessions/"));
        assert!(!is_session_dir("/home/a/.kuai/tasks/daily"));
        assert!(!is_session_dir("/home/a/sessions/x"));
    }

    #[test]
    fn 消息和原始字节可以往返() {
        let mut buf = Vec::new();
        let request = Request {
            id: 7,
            method: "git".into(),
            params: serde_json::json!({ "repo": "/r", "args": ["log"] }),
            bytes: 3,
        };
        write_message(&mut buf, &request, b"a\nb").unwrap();
        let response = Response {
            id: 7,
            chunk: true,
            bytes: 2,
            ..Default::default()
        };
        write_message(&mut buf, &response, b"\0\n").unwrap();

        let mut reader = io::BufReader::new(&buf[..]);
        let (got, payload) = read_message::<_, Request>(&mut reader).unwrap().unwrap();
        assert_eq!(got.id, 7);
        assert_eq!(got.params["args"][0], "log");
        assert_eq!(payload, b"a\nb");
        let (got, payload) = read_message::<_, Response>(&mut reader).unwrap().unwrap();
        assert!(got.chunk);
        assert_eq!(payload, b"\0\n");
        assert!(read_message::<_, Response>(&mut reader).unwrap().is_none());
    }

    #[test]
    fn 太长太大的消息当坏消息() {
        // 报了很大的附带数据：不按它分配，直接报错
        let huge = format!("{{\"id\":1,\"bytes\":{}}}\n", MAX_PAYLOAD + 1);
        let mut reader = io::BufReader::new(huge.as_bytes());
        assert!(read_message::<_, Response>(&mut reader).is_err());
        let forged = b"{\"id\":1,\"bytes\":1099511627776}\nab".to_vec();
        let mut reader = io::BufReader::new(&forged[..]);
        assert!(read_message::<_, Response>(&mut reader).is_err());
        // 报的长度在上限里、数据不够：连接中断
        let short = b"{\"id\":1,\"bytes\":5}\nab".to_vec();
        let mut reader = io::BufReader::new(&short[..]);
        let err = read_message::<_, Response>(&mut reader).unwrap_err();
        assert!(format!("{err:#}").contains(tr("读取消息附带的数据时连接中断")));
        // 一直不换行
        let long = vec![b'x'; MAX_LINE as usize + 10];
        let mut reader = io::BufReader::new(&long[..]);
        let err = read_message::<_, Response>(&mut reader).unwrap_err();
        assert!(format!("{err:#}").contains(tr("消息过长")));
    }

    #[test]
    fn 默认值不写进消息() {
        let line = serde_json::to_string(&Response {
            id: 1,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(line, r#"{"id":1}"#);
    }
}
