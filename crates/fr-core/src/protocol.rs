//! 客户端和 kuaid 之间的接口（v1）。约定和方法对照见文档库 `design/kuaid/接口-v1.md`。
//!
//! 每条消息是一行 JSON；带大块数据时（git 的输出、终端的输出、文件内容），在 JSON 的 `bytes` 字段写明
//! 长度，紧跟在这一行后面发原始字节。控制消息能直接用眼睛看，大块数据也不用为 JSON 转义多付体积。
//!
//! - 请求 [`Request`]：`method` 取 [`method`] 里的名字，`<对象>.<动作>`。
//! - 回应 [`Response`]：一条带 `result` 或 `error`（[`ApiError`]，程序只认 [`ErrorCode`]）；流是若干条
//!   `chunk` 加最后一条。kuaid 要密码、要确认主机密钥时发一条带 [`Ask`] 的消息，客户端用 `answer` 回。
//! - 握手：客户端先发 `hello`（[`HelloAsk`]），主版本对不上就不往下走。同一主版本只加不改：新加的
//!   功能登记在 [`CAPABILITIES`]，客户端忽略不认识的字段。

use crate::i18n::tr;
use crate::tf;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};

use anyhow::{Context as _, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::system::{AskHosts, HostInfo, HostState, HostsInfo, SystemAsk, SystemInfo};

/// 接口的主版本，握手时交换。破坏性的改动才加一。
pub const API: u32 = 1;

/// v1 之后新加的功能，握手时报给客户端（[`Hello::capabilities`]）。客户端用某项新功能前先看名单。
///
/// - `proxy`：主机的代理（[`crate::store::Op::SetProxy`]、`daemon.status` 的 `proxy`、等代理的
///   [`crate::proxy::Wait`]、`session.cancel_launch`、`task.cancel`）
/// - `hosts`：主机名单、密码、到主机的连接都在 kuaid 里（`host.*`、带 [`HelloAsk::host`] 的握手、
///   消息头的 `scope`，见 [`Scope`]）。别的 kuaid 来连，要它有这一项：一条 ssh 上分虚拟连接靠 `scope`
/// - `skill`：给 AI 程序的 kuai 技能（`skill.*`，见 [`crate::skill`]）
/// - `git`：kuaid 解析好的仓库数据（订阅主题 `repo`、`repo.status`、`repo.log` 这些，见
///   [`crate::repo`]）
/// - `git_write`：仓库的写（[`crate::write::METHODS`]、`repo.clone`）和写之前看的读
///   （[`method::REPO_PREP`]）
/// - `logon`：Windows 主机保存登录密码（`daemon.logon*`、`daemon.status` 的 `logon`，见 [`Logon`]）。
///   只有 Windows 上的 kuaid 报
/// - `awake`：AI 干活时不让主机睡眠（[`crate::store::Op::SetAwake`]、`daemon.status` 的 `awake`）
/// - `task_check`：定时任务的运行前检查（[`crate::tasks::Task::check`]）
/// - `sleep`：休眠闲置的对话会话（[`crate::store::Op::SetSleep`]、[`crate::agent::Info::slept`]）；
///   终端见 `term_sleep`
/// - `handoff`：转交对话会话（[`crate::agent::Open::from`]、[`crate::agent::Info::handed`]）
/// - `worktree`：新建会话时新开工作树（[`TermOpen::worktree`]、[`crate::agent::Open::worktree`]、
///   [`TermInfo::made`]）、仓库的工作树设置（[`crate::store::Op::SetWorktree`]）、`worktree.*`
/// - `programs`：主机上 AI 程序的版本、登录状态（`programs.status`，见 [`crate::programs`]）
/// - `hooks`：终端里 AI 程序的钩子上报状态（`term.hook`、[`TermInfo::hook`]）
/// - `term_sleep`：终端休眠（[`TermInfo::slept`]，往休眠的终端里输入即恢复）、会话不自动休眠
///   （[`TermInfo::no_sleep`]、`session.set` 的 `no_sleep`）、归档「继续」接上了才删归档
///   （[`TermOpen::archive`]）
/// - `term_wake`：不带输入地恢复休眠的终端（`term.wake`）
/// - `sleep_now`：马上休眠 AI 会话（`session.sleep`），休眠不了时回原因
/// - `term_argv`：新开终端时给程序和参数（[`TermOpen::argv`]），kuaid 按终端开的 shell 加引号拼成一行
/// - `fs_mode`：新建目录、文件时按给的权限位建（`fs.mkdir`、`fs.resize` 的 `mode`，Linux 映射用）
/// - `repo_vars`：新开终端时由 kuaid 照仓库展开命令里的仓库变量（[`TermLaunch::repo_vars`]）
/// - `pair`：添加手机（`pair.*`、`phone.*`，见 [`crate::pair`]）
/// - `ssh_pair`：远程页的主机当手机的跳板机（`ssh.pair.*`、`ssh.phone.*`，[`crate::pair::SshJump`]）
/// - `glance`：订阅主题 `glance`（[`crate::events::Topic::Glance`]，会话列表只在状态变了时推）
/// - `plugins`：插件的安装、启用，各家程序由谁提供（`plugin.*`，见 [`crate::plugins`]）
/// - `plugin_shots`：插件的配图（[`crate::library::Item::shots`]、`plugin.store.shot`）
/// - `notify`：通知渠道（`notify.*`，见 [`crate::notice`]）和定时任务的触发器（`task.triggers`）
/// - `system`：主机信息（`system.watch`，见 [`crate::system`]）
/// - `uses`：占用的走势、各个进程和端口、结束进程（`system.trend`、`system.uses`、`system.end`）
/// - `shells`：列出能选的 shell（[`crate::shell::LIST`]）；插件的 `@` 候选、链接识别（`plugin.mention`、
///   `plugin.link.*`）
/// - `steps`：定时任务的步骤、任务种类（`task.kinds`、`task.step`，见 [`crate::steps`]）
/// - `runners`：运行环境（`runner.kinds`，预设、`term.open`、`chat.open`、任务的 `runner`，见 [`crate::runners`]）
/// - `forges`：托管平台、合并请求和检查（`plugin.forge.*`，见 [`crate::forge`]）
/// - `search`：搜对话（`session.search`、`chat.find`、`chat.read`，见 [`crate::talk_search`]）
/// - `quota_set`：查订阅额度的开关和间隔（[`crate::store::Op::SetQuota`]）
/// - `look`：存着界面设置各台一致的部分（[`crate::store::Op::SetLook`]）
/// - `shared`：设置各台主机共用一份，[`crate::look::Part`] 的每一部分都认得
/// - `fs_rotate`：图片转方向存回文件（`fs.rotate`，见 [`crate::rotate`]）
/// - `task_zone`：任务按自己的时区运行（[`crate::tasks::Task::zone`]）
/// - `mail`：主机编号（[`crate::store::Op::SetCode`]、[`Hello::codes`]）、会话之间互发消息（`mail.*`，见
///   [`crate::mail`]、[`crate::agent::Info::awaits`]）
/// - `mcp`：MCP 服务的清单，由 Kuai 启动的会话带上（`mcp.*`，见 [`crate::mcp`]）
/// - `plugin_auto`：自动更新官方插件（[`crate::store::Op::SetPluginAuto`]）
/// - `go_on`：额度重置后自动继续（[`crate::store::Op::SetGoOn`]、`chat.go_on`、[`crate::agent::Info::rest`]）
/// - `projects`：项目有起始目录，会话带上别的目录（[`crate::store::Op::StartWorkspace`]、
///   [`crate::store::Op::AboutInWorkspace`]、`project.brief`，见 [`crate::folders`]）
pub const CAPABILITIES: &[&str] = &[
    CAP_PROXY,
    CAP_HOSTS,
    CAP_SKILL,
    CAP_GIT,
    CAP_GIT_WRITE,
    CAP_LOGON,
    CAP_AWAKE,
    CAP_TASK_CHECK,
    CAP_SLEEP,
    CAP_QUOTA_SET,
    CAP_GO_ON,
    CAP_PROJECTS,
    CAP_PLUGIN_AUTO,
    CAP_MAIL,
    CAP_CLOSE,
    CAP_TRAY,
    CAP_HANDOFF,
    CAP_WORKTREE,
    CAP_PROGRAMS,
    CAP_HOOKS,
    CAP_TERM_SLEEP,
    CAP_TERM_WAKE,
    CAP_SLEEP_NOW,
    CAP_TERM_ARGV,
    CAP_FS_MODE,
    CAP_REPO_VARS,
    CAP_PAIR,
    CAP_SSH_PAIR,
    CAP_GLANCE,
    CAP_SYNC,
    CAP_WEB,
    CAP_PRESET_PROGRAM,
    CAP_SESSION_MENTIONS,
    CAP_PLUGINS,
    CAP_PLUGIN_SHOTS,
    CAP_NOTIFY,
    CAP_SYSTEM,
    CAP_USES,
    CAP_SHELLS,
    CAP_STEPS,
    CAP_RUNNERS,
    CAP_FORGES,
    CAP_SEARCH,
    CAP_LOOK,
    CAP_SHARED,
    CAP_HOST_SYSTEM,
    CAP_SIDE,
    CAP_FS_ROTATE,
    CAP_TASK_ZONE,
    CAP_MCP,
    CAP_MCP_LOGIN,
    CAP_DESKTOP,
    CAP_SKILL_LIB,
    CAP_MEMORY,
    CAP_SOURCES,
];

/// 预设的程序和配置目录：主机上这家程序的配置目录和登录的账号（`preset.homes`）、命令是包装脚本时读出它
/// 运行的程序和设的目录（`preset.inspect`），`programs.status` 带账号和别的配置目录的登录状态；终端带着
/// 预设的配置目录启动（见 [`crate::preset::Preset::run`]）。见 [`CAPABILITIES`]。
pub const CAP_PRESET_PROGRAM: &str = "preset_program";

/// 见 [`CAPABILITIES`]。
pub const CAP_PLUGINS: &str = "plugins";

/// 见 [`CAPABILITIES`]。
pub const CAP_PLUGIN_SHOTS: &str = "plugin_shots";

/// 见 [`CAPABILITIES`]。
pub const CAP_NOTIFY: &str = "notify";

/// 远程桌面的情况（`desktop.info`），到远程页的主机临时开一条转发（[`ForwardAsk::host`]）。见 [`CAPABILITIES`]。
pub const CAP_DESKTOP: &str = "desktop";

/// 见 [`CAPABILITIES`]。
pub const CAP_SYSTEM: &str = "system";

/// 见 [`CAPABILITIES`]。
pub const CAP_USES: &str = "uses";

/// 见 [`CAPABILITIES`]。
pub const CAP_SHELLS: &str = "shells";

/// 见 [`CAPABILITIES`]。
pub const CAP_STEPS: &str = "steps";

/// 见 [`CAPABILITIES`]。
pub const CAP_RUNNERS: &str = "runners";

/// 见 [`CAPABILITIES`]。
pub const CAP_FORGES: &str = "forges";

/// 搜对话。见 [`CAPABILITIES`]。
pub const CAP_SEARCH: &str = "search";

/// 对话页的右侧栏和恢复会话：指令、记忆、MCP 服务（[`crate::about`]），一家程序有过的对话
/// （[`crate::talk_search::PAST`]）。mod 的画面、上下文的明细跟着 [`crate::agent::Info`]，不看它。见 [`CAPABILITIES`]。
pub const CAP_SIDE: &str = "side";

/// 见 [`CAPABILITIES`]。
pub const CAP_PROXY: &str = "proxy";

/// 见 [`CAPABILITIES`]。
pub const CAP_HOSTS: &str = "hosts";

/// 见 [`CAPABILITIES`]。
pub const CAP_SKILL: &str = "skill";

/// 见 [`CAPABILITIES`]。
pub const CAP_GIT: &str = "git";

/// 见 [`CAPABILITIES`]。
pub const CAP_GIT_WRITE: &str = "git_write";

/// 见 [`CAPABILITIES`]。
pub const CAP_LOGON: &str = "logon";

/// 见 [`CAPABILITIES`]。
pub const CAP_AWAKE: &str = "awake";

/// 见 [`CAPABILITIES`]。
pub const CAP_TASK_CHECK: &str = "task_check";

/// 见 [`CAPABILITIES`]。
pub const CAP_SLEEP: &str = "sleep";

/// 见 [`CAPABILITIES`]。
pub const CAP_QUOTA_SET: &str = "quota_set";

/// 见 [`CAPABILITIES`]。
pub const CAP_GO_ON: &str = "go_on";

/// 见 [`CAPABILITIES`]。
pub const CAP_PROJECTS: &str = "projects";

/// 见 [`CAPABILITIES`]。
pub const CAP_PLUGIN_AUTO: &str = "plugin_auto";

/// 见 [`CAPABILITIES`]。
pub const CAP_MAIL: &str = "mail";

/// 见 [`CAPABILITIES`]。
pub const CAP_CLOSE: &str = "close";

/// 见 [`CAPABILITIES`]。
pub const CAP_TRAY: &str = "tray";

/// 见 [`CAPABILITIES`]。
pub const CAP_HANDOFF: &str = "handoff";

/// 见 [`CAPABILITIES`]。
pub const CAP_WORKTREE: &str = "worktree";

/// 见 [`CAPABILITIES`]。
pub const CAP_PROGRAMS: &str = "programs";

/// 见 [`CAPABILITIES`]。
pub const CAP_HOOKS: &str = "hooks";

/// 见 [`CAPABILITIES`]。
pub const CAP_TERM_SLEEP: &str = "term_sleep";

/// 见 [`CAPABILITIES`]。
pub const CAP_TERM_WAKE: &str = "term_wake";

/// 见 [`CAPABILITIES`]。
pub const CAP_SLEEP_NOW: &str = "sleep_now";

/// 见 [`CAPABILITIES`]。
pub const CAP_TERM_ARGV: &str = "term_argv";

/// 见 [`CAPABILITIES`]。
pub const CAP_FS_MODE: &str = "fs_mode";

/// 见 [`CAPABILITIES`]。
pub const CAP_TASK_ZONE: &str = "task_zone";

/// 见 [`CAPABILITIES`]。
pub const CAP_MCP: &str = "mcp";

/// 见 [`CAPABILITIES`]。
pub const CAP_MCP_LOGIN: &str = "mcp_login";

/// 见 [`CAPABILITIES`]。
pub const CAP_SKILL_LIB: &str = "skill_lib";

/// 见 [`CAPABILITIES`]。
pub const CAP_MEMORY: &str = "memory";

/// 见 [`CAPABILITIES`]。
pub const CAP_SOURCES: &str = "sources";

/// 见 [`CAPABILITIES`]。
pub const CAP_FS_ROTATE: &str = "fs_rotate";

/// 见 [`CAPABILITIES`]。
pub const CAP_REPO_VARS: &str = "repo_vars";

/// 见 [`CAPABILITIES`]。
pub const CAP_PAIR: &str = "pair";

/// 见 [`CAPABILITIES`]。
pub const CAP_SSH_PAIR: &str = "ssh_pair";

/// 见 [`CAPABILITIES`]。
pub const CAP_GLANCE: &str = "glance";

/// 各台主机的配置自动同步（`sync.*`，见 [`crate::sync`]）。两边不一样的不互相同步：改了
/// [`crate::ledger`] 里记什么、怎么分组，换一个名字。
pub const CAP_SYNC: &str = "sync";

/// 见 [`CAPABILITIES`]。3.6.0 以前的界面看它交设置。
pub const CAP_LOOK: &str = "look";

/// 见 [`CAPABILITIES`]。更新以后头一次打开，先连上的是还没换掉的旧常驻进程：没有它的不交设置，里面有它
/// 不认得的部分。[`crate::look::Part`] 再加一部分，换一个名字。
pub const CAP_SHARED: &str = "shared";

/// 网页访问：内置的网关（`web.*`，见 [`crate::web`]）。
pub const CAP_WEB: &str = "web";

/// 会话里写过、提到的文件和网址（`session.mentions`，见 [`crate::mentions`]）。
pub const CAP_SESSION_MENTIONS: &str = "session_mentions";

/// 远程页的主机记着是什么系统，能手动选标志（[`crate::store::Host::system`]、[`crate::store::Host::mark`]）
pub const CAP_HOST_SYSTEM: &str = "host_system";

/// 方法名：kuaid 分发、客户端调用都用这里的常量。
pub mod method {
    pub const HELLO: &str = "hello";
    /// 握手以后换了界面语言（`{"lang": "en"}`）：kuaid 之后在这条连接上写的话照新的语言
    pub const LANG_SET: &str = "lang.set";
    pub const PING: &str = "ping";
    pub const CANCEL: &str = "cancel";
    pub const ANSWER: &str = "answer";

    pub const DAEMON_INFO: &str = "daemon.info";
    pub const DAEMON_STATUS: &str = "daemon.status";
    pub const DAEMON_PATHS: &str = "daemon.paths";
    pub const DAEMON_LOG: &str = "daemon.log";
    pub const DAEMON_UPGRADE: &str = "daemon.upgrade";
    /// 用自己这一版重新起一遍，会话留着
    pub const DAEMON_MOVE: &str = "daemon.move";
    /// 结束全部会话、退出：`{stay}`，有它就留着关，明确说启动才再起（见 [`ApiError::closed`]）
    ///
    /// [`ApiError::closed`]: super::ApiError::closed
    pub const DAEMON_SHUTDOWN: &str = "daemon.shutdown";
    pub const AUTOSTART_SET: &str = "autostart.set";
    pub const BRIDGE_AGENT: &str = "bridge.agent";
    /// 保存、清除 Windows 密码（[`super::LogonAsk`]，回 [`super::LogonReply`]）
    pub const DAEMON_LOGON: &str = "daemon.logon";
    /// 以管理员身份运行的进程领一件要提权的活（[`super::LogonTake`]，回 [`super::LogonJob`]）
    pub const DAEMON_LOGON_TAKE: &str = "daemon.logon.take";
    /// 领了活的进程报结果（[`super::LogonDone`]）
    pub const DAEMON_LOGON_DONE: &str = "daemon.logon.done";
    /// 等提权办的那件活的结果（[`super::LogonWait`]，回 [`DaemonStatus`](super::DaemonStatus)）
    pub const DAEMON_LOGON_WAIT: &str = "daemon.logon.wait";
    /// 以管理员身份运行的进程领一件改 `administrators_authorized_keys` 的活、报结果（kuaid 自己用：
    /// 提权的转接程序、`kuai --keys-task`）
    pub const DAEMON_KEYS_TAKE: &str = "daemon.keys.take";
    pub const DAEMON_KEYS_DONE: &str = "daemon.keys.done";

    pub const EVENTS_SUBSCRIBE: &str = "events.subscribe";

    pub const DIR_LIST: &str = "dir.list";
    pub const GIT_EXEC: &str = "git.exec";
    pub const REPO_WATCH: &str = "repo.watch";
    pub const REPO_SUBREPOS: &str = "repo.subrepos";
    pub const REPO_STATUS: &str = "repo.status";
    pub const REPO_LOG: &str = "repo.log";
    pub const REPO_LOG_FIND: &str = "repo.log.find";
    pub const REPO_PENDING: &str = "repo.pending";
    pub const REPO_DIFF: &str = "repo.diff";
    pub const REPO_DIFF_FILES: &str = "repo.diff.files";
    pub const REPO_COMMIT_GET: &str = "repo.commit.get";
    pub const REPO_COMMIT_UNREACHABLE: &str = "repo.commit.unreachable";
    pub const REPO_BLAME: &str = "repo.blame";
    pub const REPO_TREE_LIST: &str = "repo.tree.list";
    pub const REPO_BLOB_GET: &str = "repo.blob.get";
    pub const REPO_REFRESH: &str = "repo.refresh";
    pub const REPO_COMPARE: &str = "repo.compare";
    pub const REPO_LOCATE: &str = "repo.locate";
    pub const REPO_FILES: &str = "repo.files";
    pub const REPO_REFLOG: &str = "repo.reflog";
    pub const REPO_DANGLING: &str = "repo.dangling";
    pub const REPO_IMPACT: &str = "repo.impact";
    pub const REPO_IDENT: &str = "repo.ident";
    pub const REPO_HOOKS: &str = "repo.hooks";
    pub const REPO_OP_MESSAGE: &str = "repo.op.message";
    pub const REPO_BRANCH_CONTAINS: &str = "repo.branch.contains";
    pub const REPO_STAGED: &str = "repo.staged";
    pub const REPO_FINGERPRINT: &str = "repo.fingerprint";
    pub const REPO_REBASE_PLAN: &str = "repo.rebase.plan";
    pub const REPO_FILE_READ: &str = "repo.file.read";
    pub const REPO_FILE_VERSION: &str = "repo.file.version";
    pub const REPO_CONFLICT_MERGE: &str = "repo.conflict.merge";
    pub const REPO_CONFLICT_RESOLVED: &str = "repo.conflict.resolved";
    pub const REPO_PATCH_CHECK: &str = "repo.patch.check";
    pub const REPO_PATCH_EXPORT: &str = "repo.patch.export";
    pub const REPO_MERGE_PREVIEW: &str = "repo.merge.preview";
    pub const REPO_REV_PARSE: &str = "repo.rev.parse";
    pub const REPO_CONFIG_GET: &str = "repo.config.get";
    pub const REPO_INIT: &str = "repo.init";
    pub const REPO_FETCH: &str = "repo.fetch";
    pub const REPO_PULL: &str = "repo.pull";
    /// 回操作的流，参数见 [`crate::write::CloneAsk`]
    pub const REPO_CLONE: &str = "repo.clone";
    // 写的方法在 `crate::write::METHODS`（回的是操作的流）
    pub const OPERATION_GET: &str = "operation.get";
    pub const OPERATION_WAIT: &str = "operation.wait";
    pub const OPERATION_CANCEL: &str = "operation.cancel";
    /// 写之前看的读和建仓库（能力 `git_write`），也在 [`REPO_READS`] 里
    pub const REPO_PREP: &[&str] = &[
        REPO_FINGERPRINT,
        REPO_REBASE_PLAN,
        REPO_FILE_READ,
        REPO_FILE_VERSION,
        REPO_CONFLICT_MERGE,
        REPO_CONFLICT_RESOLVED,
        REPO_PATCH_CHECK,
        REPO_PATCH_EXPORT,
        REPO_MERGE_PREVIEW,
        REPO_REV_PARSE,
        REPO_CONFIG_GET,
        REPO_INIT,
    ];
    /// 仓库的读和建仓库（能力 `git`，[`REPO_PREP`] 要 `git_write`），kuaid 都在自己的线程里做
    pub const REPO_READS: &[&str] = &[
        REPO_STATUS,
        REPO_LOG,
        REPO_LOG_FIND,
        REPO_PENDING,
        REPO_DIFF,
        REPO_DIFF_FILES,
        REPO_COMMIT_GET,
        REPO_COMMIT_UNREACHABLE,
        REPO_BLAME,
        REPO_TREE_LIST,
        REPO_BLOB_GET,
        REPO_REFRESH,
        REPO_COMPARE,
        REPO_LOCATE,
        REPO_FILES,
        REPO_REFLOG,
        REPO_DANGLING,
        REPO_IMPACT,
        REPO_IDENT,
        REPO_HOOKS,
        REPO_OP_MESSAGE,
        REPO_BRANCH_CONTAINS,
        REPO_STAGED,
        REPO_FINGERPRINT,
        REPO_REBASE_PLAN,
        REPO_FILE_READ,
        REPO_FILE_VERSION,
        REPO_CONFLICT_MERGE,
        REPO_CONFLICT_RESOLVED,
        REPO_PATCH_CHECK,
        REPO_PATCH_EXPORT,
        REPO_MERGE_PREVIEW,
        REPO_REV_PARSE,
        REPO_CONFIG_GET,
        REPO_INIT,
    ];

    pub const SESSION_LIST: &str = "session.list";
    pub const SESSION_GET: &str = "session.get";
    pub const SESSION_CLOSE: &str = "session.close";
    pub const SESSION_ARCHIVE: &str = "session.archive";
    pub const SESSION_SET: &str = "session.set";
    /// 看过了这几个会话（`{ "ids": [..] }`，见 [`super::TermInfo::seen_ms`]）；没有的跳过
    pub const SESSION_SEEN: &str = "session.seen";
    /// 马上休眠 AI 会话（`{ "id" }`，能力 `sleep_now`）：AI 在工作、等确认，输入区有没发的字，下面有命令在
    /// 跑时不休眠，回 `conflict` 和原因
    pub const SESSION_SLEEP: &str = "session.sleep";
    /// 往终端会话的输入框里插一段字，不按回车（[`super::SessionInsert`]）
    pub const SESSION_INSERT: &str = "session.insert";
    pub const SESSION_DIR: &str = "session.dir";
    /// 会话里写过、提到的文件和网址（[`crate::mentions::MentionsAsk`]，回 [`crate::mentions::Mentions`]）
    pub const SESSION_MENTIONS: &str = "session.mentions";

    /// 添加手机（见 [`crate::pair`]，能力 `pair`）
    pub const PAIR_CHECK: &str = "pair.check";
    pub const PAIR_START: &str = "pair.start";
    pub const PAIR_LIST: &str = "pair.list";
    pub const PAIR_ANSWER: &str = "pair.answer";
    pub const PAIR_CANCEL: &str = "pair.cancel";
    /// 跳板机试连主机的 SSH 端口
    pub const PAIR_PROBE: &str = "pair.probe";
    /// 手机连这台电脑、连跳板机的地址（[`crate::pair::Addresses`]）：网页端用，网页列不了这台电脑的网卡
    pub const PAIR_ADDRESSES: &str = "pair.addresses";
    /// 等弹 UAC 代写公钥的那件办完（[`crate::pair::Wait`]）
    pub const PAIR_WAIT: &str = "pair.wait";
    pub const PHONE_LIST: &str = "phone.list";
    pub const PHONE_REMOVE: &str = "phone.remove";
    pub const SSH_PAIR_CHECK: &str = "ssh.pair.check";
    pub const SSH_PAIR_START: &str = "ssh.pair.start";
    pub const SSH_PAIR_ALLOW: &str = "ssh.pair.allow";
    pub const SSH_PAIR_CANCEL: &str = "ssh.pair.cancel";
    pub const SSH_PAIR_PROBE: &str = "ssh.pair.probe";
    pub const SSH_PHONE_LIST: &str = "ssh.phone.list";
    pub const SSH_PHONE_REMOVE: &str = "ssh.phone.remove";
    pub const SESSION_CANCEL_LAUNCH: &str = "session.cancel_launch";

    pub const TERM_OPEN: &str = "term.open";
    pub const TERM_ATTACH: &str = "term.attach";
    pub const TERM_INPUT: &str = "term.input";
    pub const TERM_RESIZE: &str = "term.resize";
    pub const TERM_PROGRAMS: &str = "term.programs";
    pub const TERM_CAPTURE: &str = "term.capture";
    pub const TERM_SEND: &str = "term.send";
    pub const TERM_KEYS: &str = "term.keys";
    pub const TERM_RECORD: &str = "term.record";
    /// 终端里的 AI 程序的钩子报来的（[`super::TermHook`]，由 `kuai hook` 发）
    pub const TERM_HOOK: &str = "term.hook";
    /// 恢复休眠的终端，不带输入（能力 `term_wake`）
    pub const TERM_WAKE: &str = "term.wake";
    /// 休眠的、归档的终端，定时任务的一次运行里那个 AI 程序的对话（程序自己存的）：参数是
    /// [`crate::agent::HistoryAsk`]（`id` 是终端的编号，归档的是 [`ARCHIVE_TERM`] 加归档的编号，运行的是
    /// [`RUN_TERM`] 加运行的编号；`before` 为 0 取最后的 `limit` 条，否则取第 `before` 条之前的），回
    /// [`crate::agent::History`]。读得出的看 [`TermSlept::talk`]、[`Archived::talk`]、
    /// [`crate::tasks::Run::talk`]
    pub const TERM_TRANSCRIPT: &str = "term.transcript";

    pub const ARCHIVE_LIST: &str = "archive.list";
    pub const ARCHIVE_VIEW: &str = "archive.view";
    pub const ARCHIVE_RENAME: &str = "archive.rename";
    pub const ARCHIVE_DELETE: &str = "archive.delete";

    pub const CHAT_OPEN: &str = "chat.open";
    pub const CHAT_WATCH: &str = "chat.watch";
    pub const CHAT_SEND: &str = "chat.send";
    pub const CHAT_ANSWER: &str = "chat.answer";
    pub const CHAT_SET: &str = "chat.set";
    pub const CHAT_CANCEL: &str = "chat.cancel";
    /// 排着队的话马上交给程序，不等手上的干完（能不能看 [`crate::agent::Info::push`]）
    pub const CHAT_PUSH: &str = "chat.push";
    /// 这个会话额度重置后替不替人继续（参数 [`crate::agent::GoOn`]）
    pub const CHAT_GO_ON: &str = "chat.go_on";
    /// 旁问（参数 [`crate::agent::AsideAsk`]）：问一句、收起、打开、交给子任务。能不能看
    /// [`crate::agent::Info::asides`]
    pub const CHAT_ASIDE: &str = "chat.aside";
    /// 从「新建对话」开的没起来（[`crate::agent::Status::Failed`]）：再来一次；第一句话没交成
    /// （[`crate::agent::Status::Unsent`]）：再交一次
    pub const CHAT_RESTART: &str = "chat.restart";
    pub const CHAT_IMAGE: &str = "chat.image";
    pub const CHAT_HISTORY: &str = "chat.history";
    /// 见 [`crate::talk_search::FindAsk`]
    pub const CHAT_FIND: &str = "chat.find";
    /// 见 [`crate::talk_search::ReadAsk`]
    pub const CHAT_READ: &str = "chat.read";
    pub const CHAT_CAPS: &str = "chat.caps";
    pub const CHAT_FILES: &str = "chat.files";
    pub const QUOTA_GET: &str = "quota.get";
    /// 用一张重置卡（参数 [`crate::quota::Source`]，回 [`crate::quota::Reset`]）
    pub const QUOTA_RESET: &str = "quota.reset";

    /// 为会话新建的工作树现在怎样（参数 [`crate::worktree::Made`]，回 [`crate::worktree::Status`]）
    pub const WORKTREE_STATUS: &str = "worktree.status";
    /// 删掉工作树、分支留着（`repo`、`path`）；还有会话开在里面、有未提交的改动的不删
    pub const WORKTREE_REMOVE: &str = "worktree.remove";
    /// 仓库的工作树（`repo`；回 `items`：[`crate::worktree::Row`]）
    pub const WORKTREE_LIST: &str = "worktree.list";
    /// 主机上 AI 程序的情况（[`crate::programs::ProgramsAsk`]；回 [`crate::programs::Programs`]）
    pub const PROGRAMS_STATUS: &str = "programs.status";
    /// 一家程序在主机上的配置目录和登录的账号（[`crate::programs::HomesAsk`]；回
    /// [`crate::programs::Homes`]）。能力 `preset_program`
    pub const PRESET_HOMES: &str = "preset.homes";
    /// 命令是包装脚本、别名时读出它运行的程序和设的配置目录（[`crate::programs::InspectAsk`]；回
    /// [`crate::programs::Inspected`]）。能力 `preset_program`
    pub const PRESET_INSPECT: &str = "preset.inspect";

    pub const FS_LIST: &str = "fs.list";
    pub const FS_STAT: &str = "fs.stat";
    pub const FS_READ: &str = "fs.read";
    pub const FS_WRITE: &str = "fs.write";
    pub const FS_MKDIR: &str = "fs.mkdir";
    pub const FS_REMOVE: &str = "fs.remove";
    pub const FS_RENAME: &str = "fs.rename";
    pub const FS_PWRITE: &str = "fs.pwrite";
    pub const FS_RESIZE: &str = "fs.resize";
    pub const FS_TOUCH: &str = "fs.touch";
    pub const FS_SPACE: &str = "fs.space";
    pub const FS_CHMOD: &str = "fs.chmod";
    pub const FS_SYNC: &str = "fs.sync";
    pub const FS_UPLOAD: &str = "fs.upload";
    /// 图片转方向存回文件（[`super::FsRotate`]，回 [`super::FsWritten`]）
    pub const FS_ROTATE: &str = "fs.rotate";
    pub const DROP_LIST: &str = "drop.list";
    pub const DROP_DELETE: &str = "drop.delete";

    pub const STATE_GET: &str = "state.get";
    pub const STATE_APPLY: &str = "state.apply";

    pub const RELAY_OPEN: &str = "relay.open";
    pub const RELAY_INPUT: &str = "relay.input";
    /// 开一条 TCP 连接，字节同转接（[`super::NetOpen`]）：这台自己连，或经名单里的一台
    pub const NET_OPEN: &str = "net.open";
    /// `kuaid --ssh-via` 问连远程页的主机走哪几条路径（[`super::RouteAsk`]）
    pub const SSH_ROUTE: &str = "ssh.route";
    /// `kuaid --ssh-via` 报直连试的结果（[`super::RouteReport`]）
    pub const SSH_ROUTE_REPORT: &str = "ssh.route.report";

    /// 见 [`super::ScopeOpen`]
    pub const SCOPE_OPEN: &str = "scope.open";
    pub const SCOPE_CLOSE: &str = "scope.close";
    pub const SCOPE_ACK: &str = "scope.ack";

    /// 名单的增删改和别的记录一样走 `state.apply`（[`crate::store::Op::AddServer`] 等）
    pub const HOST_TEST: &str = "host.test";
    pub const HOST_SECRET_SET: &str = "host.secret.set";
    pub const HOST_SECRET_DELETE: &str = "host.secret.delete";
    pub const HOST_SECRET_STATUS: &str = "host.secret.status";
    /// 读出存着的那条（`{ "secret" }`）：界面上点了「显示」「复制」才要，命令行不给
    pub const HOST_SECRET_SHOW: &str = "host.secret.show";
    pub const HOST_FORWARD: &str = "host.forward";
    /// 名单里不经 ssh 的一台（`{ "server", "wake" }`，`wake`：没开着的可不可以开起来）是什么系统、
    /// 要不要一直连着（[`super::HostReach`]）：别的 kuaid 要经这台连它（`relay.open`）时先问
    pub const HOST_REACH: &str = "host.reach";

    /// 主机信息（[`super::SystemAsk`]）：隔几秒一份，取消为止
    pub const SYSTEM_WATCH: &str = "system.watch";
    /// 走势（[`crate::system::TrendAsk`] → [`crate::system::Trend`]）
    pub const SYSTEM_TREND: &str = "system.trend";
    /// 各个进程、在听着的端口（[`crate::system::UsesAsk`]）：约 2 秒一份 [`crate::system::Uses`]，取消为止
    pub const SYSTEM_USES: &str = "system.uses";
    /// 结束一个进程（[`crate::system::EndAsk`]）
    pub const SYSTEM_END: &str = "system.end";
    /// 这台自己的远程桌面（没有参数 → [`crate::rdp::DesktopInfo`]）
    pub const DESKTOP_INFO: &str = "desktop.info";

    pub const SSH_OPEN: &str = "ssh.open";
    pub const SSH_LOAD: &str = "ssh.load";
    /// 两台主机的 kuaid 互相交换（[`crate::sync::Exchange`]）。同步的种类、字段变了就换末尾的号
    pub const SYNC_EXCHANGE: &str = "sync.exchange.11";
    /// 登录进来的主机说自己是谁、以后凭哪把钥匙登录（[`crate::pass::Enter`]）
    pub const HOST_ENTER: &str = "host.enter";
    /// 允许、不允许一台主机登录其他主机，或者从名单里移除它（[`crate::pass::PassAsk`]）
    pub const HOST_PASS: &str = "host.pass";
    /// 请求登录其他主机：在能登录的主机上点允许
    pub const HOST_ASK: &str = "host.ask";
    /// 退出主机名单：别处当它移除了，这台的名单只留自己
    pub const HOST_LEAVE: &str = "host.leave";
    /// 重装了系统的主机换了标识，新的那台（`{id}`，名单里的编号）接替旧的（`{old}`）：用它的名称和设置，旧的移除
    pub const HOST_SUCCEED: &str = "host.succeed";
    /// 这台是克隆出来的，换一个标识、退出名单（`{run}`，见 [`super::DaemonInfo::run`]）；办好了常驻进程重启
    pub const HOST_RENEW: &str = "host.renew";
    /// 写进、删掉等着的各台主机的公钥（[`crate::sync::Status::waiting`]）；回的 `elevate` 要客户端照着运行
    pub const HOST_KEYS: &str = "host.keys";
    /// 生成加入码（[`crate::join::StartAsk`] → [`crate::join::Started`]）
    pub const HOST_JOIN_START: &str = "host.join.start";
    /// 加入码用了没有（`{id}` → [`crate::join::State`]）
    pub const HOST_JOIN_STATE: &str = "host.join.state";
    /// 作废加入码（`{id}`）
    pub const HOST_JOIN_CANCEL: &str = "host.join.cancel";
    /// 拿着加入码加入（[`crate::join::JoinAsk`] → [`crate::join::Joined`]）
    pub const HOST_JOIN: &str = "host.join";
    /// `kuai --pair` 转来新机器交上来的
    pub const HOST_JOIN_TAKE: &str = "host.join.take";
    /// `kuai --pair` 写好了公钥，要回答新机器的
    pub const HOST_JOIN_FINISH: &str = "host.join.finish";
    /// 这台和各台同步得怎么样（[`crate::sync::Status`]）；`now` 为真时马上同步一次
    pub const SYNC_STATUS: &str = "sync.status";
    /// 没装成的插件马上再试（[`crate::sync::Pick`]）
    pub const SYNC_RETRY: &str = "sync.retry";
    /// 会话之间互发消息，见 [`crate::mail`]。前一个是会话里的 AI 用的，后面几个是主机之间的
    pub const MAIL_SEND: &str = "mail.send";
    pub const MAIL_DELIVER: &str = "mail.deliver";
    pub const MAIL_PULL: &str = "mail.pull";
    pub const MAIL_FIND: &str = "mail.find";
    pub const SSH_SECRET_LIST: &str = "ssh.secret.list";
    /// 同 [`HOST_SECRET_SHOW`]；插件连的主机另写哪一格（`field`）
    pub const SSH_SECRET_SHOW: &str = "ssh.secret.show";
    pub const SSH_SECRET_SET: &str = "ssh.secret.set";
    pub const SSH_SECRET_DELETE: &str = "ssh.secret.delete";
    /// 这台 `~/.ssh` 里的私钥
    pub const SSH_KEY_LIST: &str = "ssh.key.list";
    pub const SSH_KEY_CREATE: &str = "ssh.key.create";
    pub const SSH_KEY_IMPORT: &str = "ssh.key.import";
    pub const SSH_KEY_INSTALL: &str = "ssh.key.install";
    /// 这台和名单里各台 `~/.ssh` 里的私钥（「未导入」，[`super::KeyScan`]）
    pub const SSH_KEY_SCAN: &str = "ssh.key.scan";
    /// 把这台或名单里某台 `~/.ssh` 里的一把导入成 Kuai 的密钥
    pub const SSH_KEY_ADOPT: &str = "ssh.key.adopt";
    /// 读这台 `~/.ssh` 里一把私钥的内容（别的主机导入它时，经链路问）
    pub const SSH_KEY_READ: &str = "ssh.key.read";
    /// 删掉 Kuai 的一把密钥
    pub const SSH_KEY_DELETE: &str = "ssh.key.delete";
    /// 这台上哪些程序存着会话、各几台
    pub const SSH_IMPORT_SCAN: &str = "ssh.import.scan";
    /// 读出一个来源里的主机（程序存的会话，选的文件）
    pub const SSH_IMPORT_READ: &str = "ssh.import.read";
    /// 把勾选的存进主机表
    pub const SSH_IMPORT_APPLY: &str = "ssh.import.apply";
    pub const SSH_EXPORT: &str = "ssh.export";
    pub const SSH_FORWARD_START: &str = "ssh.forward.start";
    pub const SSH_FORWARD_STOP: &str = "ssh.forward.stop";
    pub const SSH_FORWARD_STATES: &str = "ssh.forward.states";
    pub const SSH_FORWARD_OPEN: &str = "ssh.forward.open";

    pub const SFTP_LIST: &str = "sftp.list";
    pub const SFTP_STAT: &str = "sftp.stat";
    pub const SFTP_MKDIR: &str = "sftp.mkdir";
    pub const SFTP_REMOVE: &str = "sftp.remove";
    pub const SFTP_RENAME: &str = "sftp.rename";
    pub const SFTP_CHMOD: &str = "sftp.chmod";
    pub const SFTP_COPY: &str = "sftp.copy";
    pub const SFTP_OPEN: &str = "sftp.open";
    pub const SFTP_READ: &str = "sftp.read";
    pub const SFTP_WRITE: &str = "sftp.write";
    pub const SFTP_CLOSE: &str = "sftp.close";

    pub const TASK_GET: &str = "task.get";
    pub const TASK_APPLY: &str = "task.apply";
    pub const TASK_RUN: &str = "task.run";
    pub const TASK_CANCEL: &str = "task.cancel";
    /// 运行后失败的那一步和它后面的重做一遍（`{ "run" }`），还在原来那次运行的工作树、分支上
    pub const TASK_REDO: &str = "task.redo";
    pub const TASK_SCREEN: &str = "task.screen";
    /// 一次运行里一步的输出：`{run, index}`（从 0 数）→ [`crate::steps::StepOutput`]
    pub const TASK_STEP: &str = "task.step";
    /// 「继续对话」：开对话会话接着这次运行的程序会话：`{run}` → `{id}`
    pub const TASK_CONTINUE: &str = "task.continue";
    pub const MODELS_LIST: &str = "models.list";

    /// 给 AI 程序的 kuai 技能（见 [`crate::skill`]）
    pub const SKILL_LIST: &str = "skill.list";
    pub const SKILL_INSTALL: &str = "skill.install";
    pub const SKILL_UNINSTALL: &str = "skill.uninstall";
    pub const SKILL_SHOW: &str = "skill.show";
    pub const TRUST_GET: &str = "trust.get";
    pub const TRUST_GRANT: &str = "trust.grant";
    /// 网页访问的设置和登录着的浏览器（[`crate::web::Status`]）
    pub const WEB_GET: &str = "web.get";
    /// 改网页访问的设置（[`crate::web::Set`]），回新的 [`crate::web::Status`]
    pub const WEB_SET: &str = "web.set";
    /// 出一个一次有效的登录码（[`crate::web::Code`]）
    pub const WEB_CODE: &str = "web.code";
    /// 移除一个登录着的浏览器：`{id}`
    pub const WEB_REVOKE: &str = "web.revoke";
}

/// 错误码：程序只认它，[`ApiError::message`] 给人看。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 参数缺了、类型不对
    BadRequest,
    /// 没有这个方法
    UnknownMethod,
    /// 对象不存在：终端已结束、主机已删
    NotFound,
    /// 修订号对不上、已经有了、现在的状态不允许
    Conflict,
    /// 这台主机、这个版本做不了
    Unsupported,
    /// 没有权限
    Denied,
    /// 执行了但失败：git、ssh 报错
    Failed,
    /// 被取消
    Cancelled,
    /// kuaid 自己的错
    Internal,
}

/// 回应里的错误。kuaid 里用 `bail!(ApiError::new(…))` 抛，回给客户端时原样带上错误码；别的错误都算
/// [`ErrorCode::Failed`]。客户端收到后也包成 `anyhow::Error`，要看错误码就 [`ApiError::code_of`]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> ApiError {
        ApiError {
            code,
            message: message.into(),
            details: Value::Null,
        }
    }

    pub fn with_details(mut self, details: Value) -> ApiError {
        self.details = details;
        self
    }

    /// 主机的常驻进程被人关闭了（`daemon.shutdown` 带 `stay`），不自己拉起来：转接程序替它回这个。要明确
    /// 说启动（[`HelloAsk::start`]、`kuaid --connect --start`、`kuai daemon start`）才起。
    pub fn closed() -> ApiError {
        ApiError::new(ErrorCode::NotFound, crate::i18n::tr("常驻进程已关闭"))
            .with_details(serde_json::json!({ "daemon": "closed" }))
    }

    /// 是不是 [`Self::closed`]。
    pub fn is_closed(&self) -> bool {
        self.details["daemon"] == "closed"
    }

    /// 这个错误的起因是不是 [`Self::closed`]。
    pub fn closed_in(err: &anyhow::Error) -> bool {
        err.chain()
            .find_map(|cause| cause.downcast_ref::<ApiError>())
            .is_some_and(ApiError::is_closed)
    }

    /// `not_found` 的错误：要的东西不在了（会话已结束、归档已删）。
    pub fn not_found(message: impl Into<String>) -> anyhow::Error {
        ApiError::new(ErrorCode::NotFound, message).into()
    }

    /// 把任意错误写成回应里的样子：链上有 [`ApiError`] 就用它的错误码，消息照整条链写。
    pub fn from_anyhow(err: &anyhow::Error) -> ApiError {
        match err
            .chain()
            .find_map(|cause| cause.downcast_ref::<ApiError>())
        {
            Some(api) => ApiError {
                code: api.code,
                message: format!("{err:#}"),
                details: api.details.clone(),
            },
            None => ApiError::new(ErrorCode::Failed, format!("{err:#}")),
        }
    }

    /// 这个错误（或它的起因）的错误码。
    pub fn code_of(err: &anyhow::Error) -> Option<ErrorCode> {
        err.chain()
            .find_map(|cause| cause.downcast_ref::<ApiError>())
            .map(|api| api.code)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// kuaid 问客户端要的是什么（[`Ask::kind`]）：客户端按它决定怎么问。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    /// 照原文问，回答照原样给
    #[default]
    Text,
    /// 登录密码，输入不显示
    Password,
    /// 私钥口令，输入不显示
    Passphrase,
    /// 第一次连这台主机，要不要信任它的密钥：回答 `yes` 是信任
    HostKey,
    /// 插件中途要人填的（[`Ask::form`]）：回答是各字段的值（[`crate::form::Values`]）写成的 JSON
    Form,
}

/// 插件做到一半要人填的（插件的 `host.ask`）。提问框写明是哪个插件在问。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AskForm {
    /// 随 Kuai 提供的是空的，不写
    #[serde(default)]
    pub plugin: String,
    pub title: String,
    /// 纯文字，可以有几行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 要填的；没有就是只要人确认
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<crate::form::Field>,
    /// 先填上的。同一个请求里问第二遍、没带的，留着上次填的
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: crate::form::Values,
    /// 上次填的哪几格不对（字段的编号 → 原因）：写在那一格下面
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, String>,
    /// 按钮上的字；空的是「确定」
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub confirm: String,
}

/// kuaid 发给客户端的提问：服务器上的 git、ssh 要密码，或者要确认主机密钥。客户端用 `answer`
/// 回答，参数 `{id, answer}`，`answer` 为 null 是取消。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: u64,
    /// 引起这次提问的请求的编号；不知道是哪个时为 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub request: u64,
    pub kind: AskKind,
    /// git、ssh 给的原文
    pub prompt: String,
    /// 主机密钥的提问拆出来的：主机、密钥类型、指纹。别的提问里 `host` 是 `~/.ssh/config` 里的跳板机
    /// （`用户@主机`）：名单里没有它，没有 `server`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// 登录哪台主机时问的：kuaid 名单（或远程页）里那台的 id，跳板机是跳板机自己的。git 问的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// 这一种（密码、口令）同一次登录里已经答过：上次的不对
    #[serde(default, skip_serializing_if = "is_false")]
    pub retry: bool,
    /// [`AskKind::Form`] 的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<Box<AskForm>>,
}

impl Ask {
    /// 按提问的原文认出是什么。
    pub fn new(id: u64, request: u64, prompt: &str) -> Ask {
        let mut ask = Ask {
            id,
            request,
            kind: AskKind::Text,
            prompt: prompt.to_string(),
            ..Ask::default()
        };
        if let Some(key) = crate::askpass::host_key_prompt(prompt) {
            ask.kind = AskKind::HostKey;
            ask.host = Some(key.host);
            ask.key_type = Some(key.key_type);
            ask.fingerprint = Some(key.fingerprint);
            return ask;
        }
        let lower = prompt.to_lowercase();
        ask.kind = if lower.contains("passphrase") {
            AskKind::Passphrase
        } else if lower.contains("password") || lower.contains("密码") {
            AskKind::Password
        } else {
            AskKind::Text
        };
        ask
    }
}

/// `hello` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HelloAsk {
    /// 客户端说的主版本（[`API`]）
    #[serde(default)]
    pub api: u32,
    /// `<名字>/<版本>`，比如 `kuai/2.0.0`、`kuai-cli/2.0.0`
    #[serde(default)]
    pub client: String,
    /// 给人看的文字用哪种语言：`zh-CN`、`en`；空着按 kuaid 自己的
    #[serde(default)]
    pub lang: String,
    /// 1.x 的客户端发的协议版本：有它说明是旧客户端，回「请升级」
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// 这条连接要通到哪台主机：kuaid 名单里的主机的 id，它名下的再往后一台写 `sa>sb`。空着是连
    /// kuaid 自己。不空时由 kuaid 连过去（它到一台主机只有一条 ssh，各个客户端共用），握手的结果是
    /// 那台主机的 [`Hello`]（之前可能提问、回几块 [`HostEvent`]），之后这条连接上的消息都原样转给
    /// 它；那头断了，回一条 `id` 为 0 的错误再关掉这条连接
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 连过来的是哪台主机的 kuaid（机器标识）：没有登录权的不接，撤掉时断开它。客户端不填
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// 连 `host` 时不许问人（后台重连）：要密码、要确认主机密钥就失败
    #[serde(default, skip_serializing_if = "is_false")]
    pub quiet: bool,
    /// 连 `host` 时不用现成的那条 ssh：断开重拨（共用它的别的客户端跟着断开，各自再连）。给人手动
    /// 「重新连接」用
    #[serde(default, skip_serializing_if = "is_false")]
    pub redial: bool,
    /// 连 `host` 时它的常驻进程被关闭了（[`ApiError::closed`]）也拉起来：人点了「启动」
    #[serde(default, skip_serializing_if = "is_false")]
    pub start: bool,
    /// 连 `host` 时主机上没有 kuaid、要装：客户端随带的安装包在哪。没给的话 kuaid 只装得了和自己
    /// 同系统同架构的主机（用它自己这份）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Bundle>,
}

/// 客户端随带的各平台 kuaid（[`HelloAsk::bundle`]）。文件在 kuaid 那台电脑上：只有和 kuaid 同一台
/// 电脑上的客户端才给得出。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    /// 装到主机上 `~/.kuai/` 下的目录名（`<版本>-<哈希>`）
    pub build: String,
    pub kits: Vec<Kit>,
}

/// 一种平台的 kuaid（见 [`Bundle`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kit {
    /// 系统：`linux`、`windows`
    pub os: String,
    /// 主机报的 CPU 架构：Linux 上是 `uname -m`（`x86_64`、`aarch64`），Windows 上是
    /// `%PROCESSOR_ARCHITECTURE%`（`AMD64`、`ARM64`）
    pub arch: String,
    /// 要装的文件，程序（`kuaid`、`kuaid.exe`）在最前
    pub files: Vec<KitFile>,
}

/// 安装包里的一个文件：装到主机上叫什么、现在在这台电脑的哪里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitFile {
    pub name: String,
    pub path: String,
}

/// 带 `host` 的 `hello` 在登录阶段失败（连不上、登录不了、跳板机转接不过去）时错误里的 `details`。
/// 登录上以后的失败（装不上、启动不了、握手不成）没有它。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialFailure {
    pub at: FailedAt,
    /// ssh 的原话（去掉了主机密钥警告四周的那圈 `@`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ssh: String,
    /// 原因，不带是哪台、ssh 的原话（「登录被拒绝：…」「连接超时」）；跳板机转接不过去的是整句
    pub reason: String,
    /// ssh 说登录被拒绝：密钥、密码不对，或者取消了输入。连不上、超时不算
    #[serde(default, skip_serializing_if = "is_false")]
    pub denied: bool,
    /// 密码要向密钥来源取，没取到（`reason` 是为什么）：再试一次、手工输入都不会发生
    #[serde(default, skip_serializing_if = "is_false")]
    pub unfetched: bool,
}

/// 登录阶段的哪一步失败了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailedAt {
    /// 连不上、登录不了第几台跳板机（从 0 数）
    Jump(usize),
    /// 第几台跳板机登录上了，但从它连不到下一台（或者目标主机）
    Forward(usize),
    /// 连不上、登录不了目标主机
    Login,
}

impl DialFailure {
    /// 要人来处理：登录被拒绝、主机密钥变了或者还没信任。过一会儿自己再试也是一样，登录被拒绝的
    /// 一直试还会被主机当成在猜密码。连不上、超时、名字解析不了（多半是断网）不算。
    pub fn needs_user(&self) -> bool {
        self.denied
            || self.ssh.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || self.ssh.contains("Host key verification failed")
    }

    /// 错误里带着的这一份（[`ApiError::details`]）。
    pub fn of(err: &anyhow::Error) -> Option<DialFailure> {
        err.chain()
            .find_map(|cause| cause.downcast_ref::<ApiError>())
            .and_then(|api| serde_json::from_value(api.details.clone()).ok())
    }
}

/// `host.secret.set` 的参数：存下名单里一台主机登录用的密码或私钥口令（已有就换掉）。存在 kuaid 那台
/// 电脑上。`host.secret.delete {host}` 删掉，`host.secret.status {host}` 问有没有；三个方法的结果都是
/// [`HostSecret`]。原文只有 `host.secret.show` 给。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostSecretSet {
    /// 主机的 id
    pub host: String,
    /// 密码，或者引用（[`crate::secrets::SecretRef`]，写成对象、写成它的 JSON 文字都行）
    #[serde(deserialize_with = "crate::secrets::either")]
    pub secret: String,
    /// 这是哪一种。给了就核对：和主机现在的登录方式对不上（输入以后改过设置）回 `conflict`，不存
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SecretKind>,
    /// 填的时候这台主机的那种登录（[`crate::secrets::binding_of`]）。给了就核对：地址、登录方式、
    /// 私钥文件在输入以后被改过（别的窗口、命令行）回 `conflict`，不存：给旧地址填的密码不存给新地址。
    /// 旧版 kuaid 不认，照旧存
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    /// 已经存着对得上现在这种登录的就不换（交接旧钥匙圈里的时用，不盖掉新存的）。旧版 kuaid 不认，
    /// 照旧换
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_usable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// 登录密码（主机用密码登录）
    Password,
    /// 私钥口令（主机用密钥登录）
    Passphrase,
}

/// 一台主机存着的密码、口令的情况。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSecret {
    pub status: SecretStatus,
    /// 存的是引用：从哪取
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<crate::secrets::SecretRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretStatus {
    /// 存着，连接时会用
    Usable,
    /// 存着，但是给别的登录方式、地址或私钥文件存的，连接时不用
    Stale,
    /// 没存
    Absent,
    /// 读不了，不知道存没存（Windows 上常驻进程在经 ssh 登录的会话里）
    Unknown,
}

/// `host.test` 的参数：照这份设置登录一次，看主机的情况。不装、不启动 kuaid，主机上什么都不留，
/// 名单不动。途中可能提问（密码、口令、主机密钥），经跳板机的回几块 [`HostEvent`]（只有 `stage`）；
/// 登录阶段失败的错误带 [`DialFailure`]；可以取消。结果是 [`HostTested`]。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostTest {
    /// 要试的设置：还没存进名单的，或者名单里哪一台改了没存的（`id` 相同）。跳板机照名单里的；
    /// 它自己停用着也照试
    pub server: crate::store::Server,
    /// 填了、还没存的密码或口令：给了就用它，不用存着的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// 目标主机知道的密码、口令（存着的、这次运行里输入过的）不用：`secret` 没给就照常问。表单里
    /// 点了「清除」还没保存时用
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_saved: bool,
    /// 同 [`HelloAsk::bundle`]：连接时要装的是它的那一版
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Bundle>,
}

/// `host.test` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostTested {
    /// 主机的系统：`Linux`、`Windows`，别的是它自己报的名字（`Darwin`…）
    pub os: String,
    /// CPU 架构，主机自己报的（`x86_64`、`AMD64`、`aarch64`…）
    pub arch: String,
    /// 这种系统上装不装得了 kuaid
    pub supported: bool,
    /// 有没有这种系统、这种架构的安装包（随带的；没带时是 kuaid 自己这份，只有同系统同架构的）
    pub arch_supported: bool,
    /// 连接时要用的那一版 kuaid 装了没有（只看在不在，不启动）；没查出来就没有这一项
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kuaid: Option<bool>,
    /// 主机上 `git --version` 的输出（`git version 2.43.0`）；找不到 git 就没有这一项
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,
}

/// `scope.open` 的参数：在这条链路上开一个虚拟连接，之后带这个 `scope` 的消息都归它。它和单独连
/// 上来的客户端一样：自己的请求编号、语言、订阅、提问。结果是 [`Hello`]。`scope.close {scope}` 关掉它
/// （等于那个客户端断开）；链路断了，上面的虚拟连接一起断开。这几个方法都只能在链路自己的连接上发。
///
/// 发起的一端是替它的前端转的：带 `ack`，认得的在 [`Hello`] 里也带上 `ack`；之后它把前端又收下了多少负载
/// 报过去（`scope.ack {scope, bytes}`，不回答），前端收得慢时终端停发、不积在中间。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScopeOpen {
    /// 发起的一端在这条链路上编的号，不为 0，不重用
    pub scope: Scope,
    /// 虚拟连接的握手：主版本、客户端名、语言（见 [`HelloAsk`]）
    #[serde(default)]
    pub api: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ack: bool,
}

/// `host.forward` 的参数：把名单里一台主机上的端口转到 kuaid 这台电脑上。kuaid 另起一个只做转发的
/// ssh，登录和连接时一样：知道的密码、口令自动回答，别的问发起的客户端。开起来了回一块
/// [`HostEvent`]（`port`），之后一直开着，到取消、客户端断开为止（结果是 `{}`）；ssh 自己结束了
/// （断线，名单里这台主机的设置改了、停用了）以错误结束。途中的提问、进度、登录阶段的失败同
/// [`HostTest`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostForward {
    /// 主机的 id
    pub host: String,
    /// 主机上的端口（它自己那边的 localhost）
    pub port: u16,
    /// kuaid 这台电脑上监听哪个端口（只听 127.0.0.1）。没给就用和 `port` 一样的，1024 以下的不用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<u16>,
    /// 那个端口用不了（被占着）就算失败，回 `conflict`；不然换一个空着的
    #[serde(default, skip_serializing_if = "is_false")]
    pub strict: bool,
    /// 连主机上的 127.0.0.1，不连 localhost：`port` 是另一台 kuaid 转出来的，只听 127.0.0.1
    /// （Windows 版 sshd 连 localhost 只试 ::1）
    #[serde(default, skip_serializing_if = "is_false")]
    pub ipv4: bool,
}

/// 带 `host` 的 `hello`、`host.test`、`host.forward` 途中回的一块（`chunk` 的 `result`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEvent {
    /// 经跳板机时：已经登录上几台了（跳板机按顺序算，最后是目标主机）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<usize>,
    /// 正在往主机上装 kuaid
    #[serde(default, skip_serializing_if = "is_false")]
    pub installing: bool,
    /// `host.forward`：转发开起来了，kuaid 这台电脑上监听的端口
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// 一条链路上除了它自己的连接，还能分出多条虚拟连接：消息头带 `scope` 的归那一条，不带的
/// （[`ROOT`]）归链路自己。kuaid 之间用：到一台主机只有一条 ssh，经它连那台主机的各个客户端各占
/// 一个 `scope`（[`ScopeOpen`]）。`scope` 必须是这一行 JSON 的第一个键、不带空格（[`write_scoped`]）。
pub type Scope = u64;

/// 链路自己的连接。
pub const ROOT: Scope = 0;

/// 没解析的一条消息：转发的一端不用知道里面是什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub scope: Scope,
    /// 那一行 JSON，不带 `scope`、不带换行
    pub line: String,
    pub payload: Vec<u8>,
}

/// SSH 会话的名字（[`SshOpen::key`]）以它开头，后面是主机的 id 和序号：`ssh/<主机>/<序号>`。
pub const SSH_KEY: &str = "ssh/";

/// 归档的会话在终端流（`archive.view`）里的编号：这个前缀加归档的编号。
pub const ARCHIVE_TERM: &str = "archive:";

/// 定时任务结束了的一次运行，读它的对话时的编号：这个前缀加运行的编号。
pub const RUN_TERM: &str = "run:";

/// 每个目录最多留这么多条归档。
pub const ARCHIVE_KEEP: usize = 50;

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

/// 一个终端会话最多记这么多条发出去的消息，多了丢掉最早的。
pub const TERM_MARKS: usize = 200;

/// 终端往回能翻多少行。
pub const TERM_HISTORY: usize = 2000;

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
    /// kuaid 问客户端要密码、要确认主机密钥（这时 `id` 为 0，编号在 [`Ask::id`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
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
    /// 接口的主版本（[`API`]）
    #[serde(default)]
    pub api: u32,
    /// v1 之后新加的功能（[`CAPABILITIES`]）
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub version: String,
    pub os: String,
    pub arch: String,
    /// `git --version` 的输出；没有 git 为空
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
    /// 它的主机编号（[`crate::store::Store::codes`]）；旧版的没有
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// 常驻进程以 root 运行（Claude Code 不许 root 跳过全部确认，见
    /// [`crate::program::Program::confirm_usable`]）
    #[serde(default)]
    pub root: bool,
    /// 终端默认开的 shell（程序路径，登录 shell，Windows 上是 sshd 配的或找到的）：客户端按它引用命令里
    /// 的参数。旧版 kuaid 为空
    #[serde(default)]
    pub shell: String,
    /// 这台主机上另有的 AI 程序（插件带来的）、哪些程序能开成对话
    #[serde(default)]
    pub programs: crate::program::Hosted,
    /// 主机的钟和时区：界面上附主机时间用。旧版的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<crate::tasks::Clock>,
}

/// `daemon.info` 的结果：常驻进程现在的情况。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonInfo {
    /// 接口的主版本；1.x 的常驻进程没有这一项（读出来是 0）
    #[serde(default)]
    pub api: u32,
    pub version: String,
    /// 同 [`Hello::build`]
    #[serde(default)]
    pub build: String,
    #[serde(default)]
    pub pid: u32,
    /// 常驻进程这次运行的号，每次不一样：标识一样、号不一样的是两台（克隆出来的系统）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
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

/// `daemon.status`、`autostart.set` 的结果：主机页「常驻进程」一栏要的。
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
    /// 设了代理时：它就绪了没有、有几个在等它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<crate::proxy::State>,
    /// 保存的 Windows 密码（只有 Windows 上的常驻进程报）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logon: Option<Logon>,
    /// AI 干活时不睡眠：开关和此刻的情况（能力 `awake`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake: Option<Awake>,
}

/// Windows 主机保存的登录密码：主机无人登录时，常驻进程经任务计划程序以完整登录运行，读得到凭据
/// 管理器（DPAPI）。密码由任务计划程序保存，kuaid 不存。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logon {
    pub state: LogonState,
    /// 任务以哪个账户运行（`计算机\用户名`）
    pub account: String,
    /// 任务带着开机触发器：「开机时启动」开着时，主机开机就启动常驻进程，不用等人登录
    #[serde(default, skip_serializing_if = "is_false")]
    pub boot: bool,
    /// 连接时自动用 Kuai 保存的 SSH 密码设置；在主机页清除后为 false，手动设置后恢复
    #[serde(default = "yes")]
    pub auto: bool,
}

/// [`Logon::state`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogonState {
    /// 没保存
    #[default]
    None,
    Saved,
    /// 上次经它启动常驻进程时登录失败：Windows 密码改了
    Invalid,
}

/// `daemon.logon` 的参数。`clear` 为真时删掉，不然保存 `password`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonAsk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear: bool,
    /// 连接时自动设置的（用 Kuai 保存的 SSH 密码）：清除过的不设，不弹 UAC，结果不报给人
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto: bool,
}

/// `daemon.logon` 的结果：办完了是 `status`；要以管理员身份办（本机的常驻进程没提权，会弹 UAC）
/// 是 `elevate`，客户端照着运行，再用 `daemon.logon.wait` 等结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<DaemonStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevate: Option<Elevate>,
}

/// 以管理员身份运行 `program args`（它领走编号为 `token` 的活）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elevate {
    pub token: String,
    pub program: String,
    pub args: Vec<String>,
}

/// `daemon.logon.take` 的参数：领编号为 `token` 的那件；没有编号是等下一件（转接程序）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonTake {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// 领到的活：用 `password` 注册任务。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonJob {
    pub token: String,
    pub password: String,
}

/// `daemon.logon.done` 的参数：办成了 `error` 为空。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonDone {
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `daemon.logon.wait` 的参数：`cancel` 是不办了（UAC 里点了取消）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogonWait {
    pub token: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cancel: bool,
}

/// [`DaemonStatus::awake`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Awake {
    /// 开着（[`crate::store::Store::awake_off`] 的反面）
    pub on: bool,
    /// 此刻在干活的会话有几个
    #[serde(default)]
    pub working: usize,
    /// 正挡着睡眠：有会话在干活，或者刚干完（过一会儿才放开）
    #[serde(default, skip_serializing_if = "is_false")]
    pub held: bool,
    /// 挡不了的原因（比如没有 systemd-inhibit）；挡得了时为空
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Awake {
    /// 挡不了的原因，用现在的语言（常驻进程写下它时用的是自己的）。
    pub fn why(&self) -> String {
        crate::i18n::restate(&self.error).unwrap_or_else(|| self.error.clone())
    }
}

/// `daemon.paths` 里的一项：kuaid 用的一个文件或目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonPath {
    /// 是什么：`program`、`root`、`log`、`state`、`tasks`、`archive`、`drop` 等
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dir: bool,
    /// 占多少字节，目录是里面全部文件的总和；不存在为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// `daemon.log` 的参数。结果和流里的每一块都是 [`LogLines`]。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogAsk {
    /// 最后几行；空着是全部
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<usize>,
    /// 只要这个时刻（Unix 秒）以后写的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// 跟着：之后写的接着推，直到取消
    #[serde(default, skip_serializing_if = "is_false")]
    pub follow: bool,
}

/// 日志里的几行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLines {
    pub lines: Vec<String>,
}

/// `term.open` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermOpen {
    /// 客户端起的名字（现在用仓库路径）：有同名的会话就接上，不另开
    #[serde(default)]
    pub key: String,
    /// 在哪个目录里开 shell
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    /// 开哪个 shell：程序和参数。空着由 kuaid 定：Linux 上是登录 shell，
    /// Windows 上是 sshd 配的默认 shell。只在新开会话时用，接上已有的会话时不管。
    /// 能选哪些见 [`crate::shell::LIST`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    /// 新开的会话里由 kuaid 替用户输入的命令和第一句话（见 [`TermLaunch`]）。接上已有的
    /// 会话时不管
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<TermLaunch>,
    /// 从哪个预设开的（见 [`SessionStart`]）。只在新开会话时记下；`launch` 等代理时界面上写它的名称
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<SessionStart>,
    /// 起的名字（见 [`TermInfo::name`]）。只在新开会话时记下
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 新开一个工作树、开在里面（`cwd` 是仓库）。只在新开会话时用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::worktree::NewWorktree>,
    /// 继续归档的会话时：原来为它新建的工作树（`cwd` 是它的目录）。目录删了先按分支建回来；新会话
    /// 照样记着它（[`TermInfo::made`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<crate::worktree::Made>,
    /// 继续归档的会话时：那条归档的编号。程序接上了 kuaid 再删它，没接上（程序马上退出了）留着。
    /// 没有 [`CAP_TERM_SLEEP`] 的 kuaid 不认，客户端自己删
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    /// 要运行的程序和参数（`kuai session new -- 程序 参数…`）：kuaid 按这个终端开的 shell 加引号拼成一行，
    /// 当作 `launch` 的命令（给了它就不看 `launch`）。客户端不知道主机上开的是 PowerShell、cmd 还是
    /// bash，引号没法在客户端加。没有 [`CAP_TERM_ARGV`] 的 kuaid 不认
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// 拿到编号就放下流的（命令行、网页、手机）：程序问终端的话由 kuaid 回答，有同名的会话时不改它的大小。不写时
    /// 等这条流回答：Windows 上控制台一起来就要问一句，没人答的话它把程序头一次问到的吞掉
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// 会话是从哪个预设开的：会话的名字、图标照它（[`TermInfo::start`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStart {
    /// 预设的名字（程序自己没设标题时会话叫它）
    pub name: String,
    /// 运行的命令（预设的是 [`crate::preset::Preset::run`]：前面带着指定的程序、配置目录）
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 从「新建对话」开的：各端先显示对话（用户切过照他切的）。别的照设置
    #[serde(default, skip_serializing_if = "is_false")]
    pub chat: bool,
    /// 新建会话页选的就是「终端」：开它的这一端不照设置显示成对话
    #[serde(skip)]
    pub term: bool,
    /// 在运行环境里运行（[`CAP_RUNNERS`]）：恢复、「继续」时照它再包一次
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<crate::runners::Picked>,
}

impl SessionStart {
    pub fn of(preset: &crate::preset::Preset) -> SessionStart {
        SessionStart {
            name: preset.name.clone(),
            command: preset.run(),
            icon: preset.icon.clone(),
            hue: preset.hue,
            chat: false,
            term: false,
            runner: crate::runners::chosen(None, preset.runner.as_ref()),
        }
    }

    /// 在主机 `host` 上继续上次的对话；这个预设没有这条命令是 None。
    pub fn resume_of(preset: &crate::preset::Preset, host: &str) -> Option<SessionStart> {
        preset.run_resume(host).map(|command| SessionStart {
            command,
            ..SessionStart::of(preset)
        })
    }

    /// 当场敲的一条命令：会话叫程序的名字。
    pub fn command(command: &str) -> SessionStart {
        SessionStart {
            name: crate::preset::program_of(command),
            command: command.to_string(),
            icon: "play".to_string(),
            hue: None,
            chat: false,
            term: false,
            runner: None,
        }
    }
}

/// 会话起的名字最长几个字（多了侧栏也放不下）。
pub const SESSION_NAME_MAX: usize = 40;

/// 新开的会话里由 kuaid 输入的那一行：和定时任务一样，提示词经环境变量
/// [`crate::task::PROMPT_ENV`] 交给程序（认不出的程序等它起来以后粘贴），kuaid 知道开的是哪种
/// shell、提示符什么时候出来。主机设了代理、还没就绪时，等它就绪再输入（见 [`crate::proxy`]），
/// 界面上写「就绪后运行」`term.open` 的 `start` 的名称，没有时写程序名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermLaunch {
    pub launch: crate::task::Launch,
    /// 第一句话；空着只输入命令
    #[serde(default)]
    pub prompt: String,
    /// 命令里的仓库变量（`$branch`、`$sha`、`$repo`、`$remote`，见 [`crate::preset::expand`]）由
    /// kuaid 照终端所在目录的仓库、开的 shell 换掉。Git 页自己换好了再交，不带它。没有
    /// [`CAP_REPO_VARS`] 的 kuaid 不认
    #[serde(default, skip_serializing_if = "is_false")]
    pub repo_vars: bool,
}

/// 终端流的第一条消息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermOpened {
    /// 会话的编号，之后的 `term.input`、`term.resize`、`session.close` 用它
    pub term: String,
    /// 这次新开的；为假说明接上的是已有的会话
    #[serde(default)]
    pub created: bool,
    /// 接上已有的会话时，后面紧跟着的还原屏幕用的输出分几段、每段多少字节。往回翻的
    /// 记录多时是两段：先是只有屏幕的一段，再是从头重画（终端重置开头）、带上往回翻的记录的整份。
    /// 客户端一段收齐了才一起处理：远程的线路上整份要传一会儿，照着一块块画，看到的是从最早的记录
    /// 一路滚下来。新开的会话是空的，客户端收到多少画多少
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restore: Vec<u64>,
}

/// 终端里发出去的一条消息。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermMark {
    /// 消息的字（去掉了提示符）
    pub text: String,
    /// 什么时候发的：1970 年以来的毫秒
    pub at: u64,
}

/// 终端流里的一条：这个会话现在记着的全部消息，从早到晚。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermMarks {
    pub marks: Vec<TermMark>,
}

/// 终端流的最后一条消息：程序结束了。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermExit {
    /// 退出码；被信号杀掉或者查不到时为空
    pub exit: Option<i32>,
    /// SSH 会话：ssh 最后报的错；正常退出的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `term.capture` 取哪一块。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureArea {
    /// 屏幕上的
    #[default]
    Screen,
    /// 滚出屏幕、往回翻才看得到的（全屏程序的备用屏没有）
    History,
    /// 往回翻的加屏幕上的
    All,
}

/// `term.capture` 的参数。结果是 `{text}`：一行一行，末尾的空行去掉。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermCapture {
    pub term: String,
    #[serde(default)]
    pub area: CaptureArea,
    /// 只要最后几行
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<usize>,
    /// 带上颜色、粗体这些样式的转义序列
    #[serde(default, skip_serializing_if = "is_false")]
    pub ansi: bool,
    /// 太长自动折到下一行的接回一行
    #[serde(default, skip_serializing_if = "is_false")]
    pub join_wrapped: bool,
}

/// `term.send` 的参数：往终端里送一段字。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermSend {
    pub term: String,
    pub text: String,
    /// 程序开了括号粘贴就包上：多行的字不会被当成几次回车
    #[serde(default = "yes")]
    pub paste: bool,
    /// 最后按一下回车
    #[serde(default, skip_serializing_if = "is_false")]
    pub enter: bool,
}

/// `term.keys` 的参数：依次按这些键。键名如 `Enter`、`Ctrl+C`、`Shift+Tab`、`F5`、`a`（见
/// [`crate::keys::parse`]）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermKeys {
    pub term: String,
    pub keys: Vec<String>,
}

/// `ssh.open` 的参数。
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
    /// 管理器里取了带上；没带的用 `ssh.secret.set` 存的
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
    /// 登录后先进这个目录（没给用主机设置的初始目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// 见 [`TermOpen::quiet`]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// SSH 会话连到哪一步了。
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
    /// 正在把输出记到这个文件（发起连接的那台电脑上的路径，见 `term.record`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// 找路：依次试的路径（直连、经别的主机）；没找路（固定直连以外的、自带 ProxyJump 的）是空的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub route: Vec<PathTry>,
    /// 连上以后经的那台断开了：它的名称
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<String>,
}

/// 连远程页的主机时一条路径试连的情况（连接图的一行）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathTry {
    /// 经的那台的机器标识；直连是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    /// 经的那台的名称
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 到经的那台（直连的不用）
    #[serde(default)]
    pub hop: Leg,
    /// 到第一台（跳板机或目标主机）的 TCP 连接
    #[serde(default)]
    pub tcp: Leg,
    /// 不通时的原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// 用了多久（毫秒），连通了才有
    #[serde(default, skip_serializing_if = "is_zero")]
    pub took: u64,
}

/// 连接图里的一段。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Leg {
    /// 还没试
    #[default]
    Idle,
    /// 正在连
    Run,
    Ok,
    Bad,
}

/// `ssh.route` 的参数：连远程页的主机 `host` 时，第一台（`to_host`、`to_port`，ssh 的 `%h`、`%p`）走哪几条
/// 路径。`tag` 是那个 ssh 的 askpass 标记，认出是哪个会话（报进度用）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteAsk {
    pub host: String,
    pub to_host: String,
    pub to_port: u16,
    #[serde(default)]
    pub tag: String,
}

/// `ssh.route` 的结果：依次试的路径。`run` 是这次找路的编号（报结果、开连接时带上）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoutePlan {
    pub run: u64,
    pub steps: Vec<RouteStep>,
}

/// 一条路径：`via` 是经的那台（名单里的 id，`name` 是它的名称），空着直连；`wait` 是连第一台最多等
/// 多久（毫秒）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteStep {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub wait: u64,
}

/// `ssh.route.report` 的参数：第 `step` 条（直连）试的结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteReport {
    pub run: u64,
    pub step: usize,
    pub ok: bool,
    #[serde(default)]
    pub took: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
}

/// `host.reach` 的结果：接入它的插件说的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostReach {
    /// `linux`、`windows`；不知道是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os: String,
    /// 里面有会话时，没人用也不断开
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
}

/// `net.open` 的参数：连 `host:port`，最多等 `wait` 毫秒；`via` 是名单里的一台（经它连），空着这台
/// 自己连。连上了字节同转接（`relay.input` 写进去，输出一块块回来，结束时回 `{code}`）。经别的主机
/// 时带上 `run`、`step`（找路的编号、第几条），报进度用。
///
/// 带 `window` 的有流量控制：两个方向上，发出去、那头还没收下的都不超过这么多字节。收下多少说多少：
/// 写进去的经结果 `{"ack": 字节数}`（不带负载的一块），输出的经 `relay.input` 的 `ack`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetOpen {
    pub host: String,
    pub port: u16,
    pub wait: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub run: u64,
    #[serde(default)]
    pub step: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub window: u64,
}

/// `ssh.load` 的参数（远程页的「负载」）。隔几秒回一份 [`SystemInfo`]；没有 `/proc` 的系统报不出，最后
/// 回的 `supported` 是假。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshLoadAsk {
    /// 主机的 id
    pub host: String,
    /// 同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
    /// 连同占用最多的进程（[`SystemInfo::top`]）：展开了才要，主机上进程多时字节不少
    #[serde(default, skip_serializing_if = "is_false")]
    pub top: bool,
}

/// `ssh.import.scan` 的结果：这台上存着会话的程序，各有几台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportScan {
    #[serde(default)]
    pub found: Vec<ImportCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportCount {
    pub source: crate::ssh_import::Source,
    pub count: usize,
}

/// `ssh.import.read` 的参数。结果是 [`crate::ssh_import::Batch`]，已和这台的主机表对照过
/// （[`crate::ssh_import::settle`]）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshImportRead {
    pub source: crate::ssh_import::Source,
    /// 选的文件（或文件夹里的）；空着是读这台上那个程序存的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ImportFile>,
    /// Kuai 文件的口令
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    /// 带上密码、私钥（别处应用时要转交）
    #[serde(default, skip_serializing_if = "is_false")]
    pub secrets: bool,
    /// 密码、私钥留在这台，给出去的不带，在这台应用时取回（网页读的；见
    /// [`crate::ssh_import::Batch::hold`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub hold: bool,
}

/// 选的一个文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportFile {
    /// 相对选的文件夹的路径（`/` 分隔）；选的是文件的是文件名
    pub path: String,
    /// 内容（base64）
    pub data: String,
}

/// `ssh.import.apply` 的结果。参数是只放了勾选的 [`crate::ssh_import::Batch`]。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshImported {
    /// 新加、更新了几台主机，新建了几个分组、几把密钥、几条端口转发、几条快捷命令
    #[serde(default)]
    pub added: usize,
    #[serde(default)]
    pub updated: usize,
    #[serde(default)]
    pub groups: usize,
    #[serde(default)]
    pub keys: usize,
    #[serde(default)]
    pub forwards: usize,
    #[serde(default)]
    pub snippets: usize,
    /// 密码没存成的主机（名称）；`unsaved_error` 是最后一次的原因
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsaved: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsaved_error: Option<String>,
    /// 存不成的私钥（名称）；`key_error` 是最后一次的原因
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unkeyed: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_error: Option<String>,
}

/// 导出的格式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// Kuai 文件：可带密码、密钥（须设口令）
    #[default]
    Kuai,
    /// `~/.ssh/config` 的写法：带端口转发、密钥文件
    Openssh,
    /// 名称,主机地址,端口,用户名,分组
    Csv,
}

/// `ssh.export` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshExportAsk {
    #[serde(default)]
    pub format: ExportFormat,
    /// 导出哪几台（[`crate::store::Host::id`]）
    pub hosts: Vec<String>,
    /// 带上分组（Kuai 文件、CSV）、快捷命令（Kuai 文件）、端口转发（Kuai 文件、OpenSSH）、
    /// 密码（Kuai 文件）、密钥（Kuai 文件；OpenSSH 写密钥文件的路径）
    #[serde(default, skip_serializing_if = "is_false")]
    pub groups: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub snippets: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forwards: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub passwords: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub keys: bool,
    /// 加密口令：带密码、密钥的 Kuai 文件必填
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
}

/// `ssh.export` 的结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshExported {
    /// 建议的文件名
    pub name: String,
    /// 内容（base64）
    pub data: String,
    /// 跳过了几台：不使用 SSH 的写不进 OpenSSH 配置、CSV
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub skipped: usize,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// `~/.ssh` 里的一把私钥（`ssh.key.list`，密钥页的「未导入」）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshKey {
    /// 文件名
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

/// `ssh.key.*` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SshKeyAsk {
    /// `ssh.key.create`、`ssh.key.import`：密钥的名称；`ssh.key.adopt`、`ssh.key.read`：`~/.ssh` 里的
    /// 文件名
    #[serde(default)]
    pub name: String,
    /// `ssh.key.create`：`ed25519`、`rsa`（4096 位）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// `ssh.key.create`：私钥口令，空的是不设
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    /// `ssh.key.import`：公钥那一行；没给就从私钥里取（设了口令的取不出来）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public: String,
    /// `ssh.key.install`：装到哪台主机
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// `ssh.key.install`、`ssh.key.delete`：Kuai 的密钥（[`crate::store::Key::id`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// `ssh.key.adopt`：在名单里哪台的 `~/.ssh` 里；空的是这台
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    /// `ssh.key.install`：同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `ssh.forward.start`、`ssh.forward.stop`、`ssh.forward.open` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ForwardAsk {
    /// 哪一条（[`crate::store::Forward::id`]）；空的是临时开一条，照下面两项（只有 `ssh.forward.open`，要有
    /// [`CAP_DESKTOP`]）
    pub id: String,
    /// 远程页的哪台主机
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 主机自己的哪个端口
    #[serde(default)]
    pub port: u16,
    /// 同 [`SshOpen::secrets`]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `ssh.forward.open` 陆续回的：那一段怎么样了。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardNow {
    /// 开起来了，监听这个端口；断了又连上的也报，那个端口被占走了就换一个
    Port(u16),
    /// 断了的原因：正在重连
    Lost(String),
}

/// 一条开着的端口转发现在怎么样（`ssh.forward.states`）。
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

/// 哪台上的哪个路径（远程页的「文件」）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    /// 主机的 id（[`crate::store::Store::server`]），由收到请求的 kuaid 连过去；省略是它所在的这台电脑
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 绝对路径，用 `/`；空的、`~` 开头的是主目录
    #[serde(default)]
    pub path: String,
}

/// `sftp.list`、`sftp.stat` 等的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpAsk {
    #[serde(flatten)]
    pub place: Place,
    /// `sftp.rename`：新的路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `sftp.rename`：目标已有文件时换掉它
    #[serde(default, skip_serializing_if = "is_false")]
    pub replace: bool,
    /// `sftp.chmod`：权限位
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    /// `sftp.open`：新建来写（已有的清空）；不给是读
    #[serde(default, skip_serializing_if = "is_false")]
    pub write: bool,
    /// 客户端自己存着的密码、私钥口令（同 [`SshOpen::secrets`]）；带过一次，这条连接上之后的请求接着用
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `sftp.read`、`sftp.write`、`sftp.close` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpHandle {
    /// `sftp.open` 给的
    pub handle: u64,
    /// `sftp.close` 写的那一头：来源的修改时间和权限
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

/// SFTP 列出来的名字能不能当成目录里的一项：不能是空的、`.`、`..`，不能带 `/` 和 NUL（这样的名字
/// 只会是主机回错了，或者故意回的）。
pub fn sftp_listable(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// 传输、编辑时，目录里的一项的名字能不能拼到目标目录下面：在 [`sftp_listable`] 之外，不能带 `\`
/// （Windows 上是分隔符，拼出来的路径能走出选定的目录）和控制字符。
pub fn sftp_name_ok(name: &str) -> bool {
    sftp_listable(name) && !name.contains('\\') && !name.chars().any(char::is_control)
}

/// `sftp.list` 的结果：目录在前，再按名字。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpListing {
    /// 规范化后的绝对路径
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub entries: Vec<SftpEntry>,
    /// 能做哪几样（插件连的主机）；没有这一格的都能
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can: Option<Vec<Can>>,
}

/// 对一处文件能做的，读以外的几样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Can {
    /// 新建、覆盖文件
    Write,
    Mkdir,
    Rename,
    Remove,
    Chmod,
    /// 这一版不认得的
    #[serde(other)]
    Other,
}

/// `sftp.copy` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SftpCopy {
    pub from: Place,
    /// 目标的完整路径（带名字）
    pub to: Place,
    /// 目标已有时：文件换掉，目录合并进去。不给就报错
    #[serde(default, skip_serializing_if = "is_false")]
    pub overwrite: bool,
    /// 两头是同一跳板机后的两台主机时让来源直接传给目标（见 kuaid 的 `sshx::direct`）；条件不够、
    /// 直传不成改由这台中转
    #[serde(default, skip_serializing_if = "is_false")]
    pub direct: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, String>,
}

/// `sftp.copy` 传到哪了。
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
    /// 这次是来源直接传给目标（[`SftpCopy::direct`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub direct: bool,
}

/// 会话是哪一种（[`TermInfo::kind`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// 终端：shell 或者在里面跑的程序
    #[default]
    Terminal,
    /// 由这台主机发起、连第三台机器的 SSH 会话
    Ssh,
}

/// `session.list` 里的一项。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TermInfo {
    /// 会话的编号（`t…`）
    pub term: String,
    #[serde(default)]
    pub kind: SessionKind,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub cwd: String,
    /// 开在仓库的另一个工作树里（名字里的是主仓库）：工作树的根目录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tree: String,
    /// 程序自己设的标题
    #[serde(default)]
    pub title: Option<String>,
    /// 起的名字（`session.set`、开会话时给的）；没起是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 列表里写的名字（kuaid 照 [`crate::session_name::labels`] 算的）。空着是还没有名字，
    /// 客户端写「终端 N」这样的（[`crate::session_name::fallback`]，按客户端的语言）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 从哪个预设开的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<SessionStart>,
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
    /// 距最近一次输出多久了（毫秒）。空着是 kuaid 升级换程序后还没有过输出。用毫秒：客户端拿它倒推「最近一次输出的时刻」，和「什么时候看过」比先后，
    /// 整秒的话差一两秒就比错了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_ms: Option<u64>,
    /// 距最近一次「干活」多久了（毫秒）：屏幕上的字连续变了几秒以上、
    /// 或者有人按过回车之后的变化才算；闲着时一下子的变化（Claude Code 检查更新时底栏闪一下、闲久了
    /// 加的提示）、Claude Code 自己压缩对话不算。客户端拿它算 AI 终端的运行中、静默、待查看和时间。
    /// 空着是还没干过活
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_ms: Option<u64>,
    /// 最近一次输出、最近一次「干活」的时刻，照主机的钟（1970 年以来的毫秒）：同一次停下的一直是同一个数，
    /// 不像上面两个要减去路上花的时间。只拿来认「是不是同一次停下」（通知只发一次）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_at: Option<u64>,
    /// 屏幕上最后一行有字的内容，列表里给人看一眼用
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// AI 最后一段文字回复的头一行（不含工具调用、开头的符号），通知正文用；认不出、不是 AI 是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
    /// 除了 shell 还有哪些程序在跑（和 `term.programs` 一样；程序已经结束的是空的）。休眠的终端报
    /// 休眠前的程序（图标照它），`term.programs` 是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub programs: Option<Vec<String>>,
    /// 终端里跑着的 AI 程序连着的对话（原生会话）：这个终端能看成对话，`chat.watch` 用终端的编号
    /// 订阅。没认出对话、这家程序没有 agent 实现的、休眠的没有
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub talk: Option<crate::agent::Brief>,
    /// 是一条 SSH 连接
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshBrief>,
    /// 在等代理就绪：就绪后才输入命令（终端）、启动程序（对话会话）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<crate::proxy::Wait>,
    /// 为这个会话新建的工作树（[`TermOpen::worktree`]）：会话结束时按仓库的设置删、问或留着
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<crate::worktree::Made>,
    /// 终端里的程序自己报的状态（AI 程序的钩子，没有钩子的往终端报的）：有就不看屏幕猜（`work_ms` 也按
    /// 它算）。没报过、回到了 shell 是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<HookState>,
    /// `hook` 是照程序往终端报的（OSC 7501）来的：它写的在做什么、等人做什么
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<crate::term_status::Record>,
    /// 休眠了的终端（见 [`TermSlept`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slept: Option<TermSlept>,
    /// 不自动休眠（用户在会话上设的，`session.set` 的 `no_sleep`）
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_sleep: bool,
    /// 距最近一次有人看它多久了（毫秒）：哪个客户端看的都算（`session.seen`），主机存着，换台电脑、换
    /// 手机看到的是同一份。空着是还没人看过
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_ms: Option<u64>,
}

impl TermInfo {
    /// 最近一次干活以后有人看过（没干过活的看过一次就算）。
    pub fn seen(&self) -> bool {
        match (self.seen_ms, self.work_ms) {
            (Some(seen), Some(work)) => seen <= work,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// 里面的 AI 程序刚打开、还没问过它（见 [`crate::agent::Brief::blank`]）。
    pub fn blank(&self) -> bool {
        self.talk.as_ref().is_some_and(|talk| talk.blank)
    }

    /// 有对话：里面跑着、休眠前跑着 Kuai 认得的 AI 程序。
    pub fn talks(&self) -> bool {
        self.talk.is_some() || (self.slept.as_ref()).is_some_and(|slept| slept.talk().is_some())
    }

    /// 正连着的对话：状态、在等什么照它报的。没有的（不能开成对话的、回到 shell 的、休眠了的）当终端看。
    pub fn talking(&self) -> Option<&crate::agent::Brief> {
        self.talk.as_ref().filter(|_| self.slept.is_none())
    }
}

/// `session.insert`：去掉控制字符和末尾的换行再插（见 [`crate::keys::insertable`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInsert {
    pub term: String,
    pub text: String,
}

/// 休眠了的终端（[`TermInfo::slept`]）：里面的 AI 程序结束了，会话和最后的画面留着（接上时照常还原），
/// 往里输入、`term.wake` 时 kuaid 用当初的启动命令接回原来的会话，程序就绪后换上新的画面、把输入的交给它。
/// `alive` 照旧是真：没有这一项的客户端当它是闲着的终端，输入照样能恢复。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSlept {
    pub reason: SleepReason,
    /// 结束程序时释放的内存（字节）；量不出来是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freed: Option<u64>,
    /// 什么时候休眠的（1970 年以来的秒数）
    pub at: u64,
    /// 正在恢复
    #[serde(default, skip_serializing_if = "is_false")]
    pub waking: bool,
    /// 上一次恢复没接上：为什么（程序最后的几行输出）。再输入回车、`term.wake` 重试
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// 往里输入的字，就绪后交给程序（客户端在底栏照着显示）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub typed: String,
    /// 输入了回车：交出去时按回车
    #[serde(default, skip_serializing_if = "is_false")]
    pub enter: bool,
    /// 休眠前里面跑的 AI 程序（`claude` 这样）。没有 `term.transcript` 的旧版 kuaid 不报，是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 存下的画面在备用屏上（全屏程序）：历史在程序自己手里，存下的只有最后一屏
    #[serde(default, skip_serializing_if = "is_false")]
    pub full_screen: bool,
}

impl TermSlept {
    /// 里面那个 AI 程序存的对话读得出（`term.transcript`）：哪家，见 [`talk_program`]。
    pub fn talk(&self) -> Option<crate::program::Program> {
        talk_program(&self.program)
    }

    /// 客户端显示它的对话、不显示存下的画面，见 [`shows_talk`]。`chat`：这个会话选的是看对话。
    pub fn transcript(&self, chat: bool) -> Option<crate::program::Program> {
        self.talk().filter(|_| shows_talk(chat, self.full_screen))
    }

    /// 存下的画面和对话能切换着看，见 [`switches`]。
    pub fn switches(&self) -> bool {
        switches(self.talk().is_some(), self.full_screen)
    }
}

/// 休眠的、归档的终端里程序 `program` 自己存的对话读得出：能开成对话的那几家。
fn talk_program(program: &str) -> Option<crate::program::Program> {
    crate::program::Program::by_bin(program).filter(|program| program.talks())
}

/// 休眠的、归档的终端显示对话还是存下的画面：休眠、归档不改变会话的展示，选的是看对话（`chat`）就显示
/// 对话；画面在备用屏上的（`full_screen`，全屏程序的历史在它自己手里，只存下最后一屏）没得选，也显示对话。
pub(crate) fn shows_talk(chat: bool, full_screen: bool) -> bool {
    chat || full_screen
}

/// 存下的画面和对话能切换着看：对话读得出（`talk`），画面往回翻得了（不是只剩最后一屏的全屏程序）。
pub(crate) fn switches(talk: bool, full_screen: bool) -> bool {
    talk && !full_screen
}

/// 终端为什么休眠（[`TermSlept::reason`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleepReason {
    /// 闲置够了（「常驻进程」里的时长）
    #[default]
    Idle,
    /// 常驻进程、电脑重启时程序被结束了
    Restart,
    /// 以后的版本加的：当闲置的看
    #[serde(other)]
    Other,
}

/// 钩子报的一件事（`term.hook`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    /// 程序启动了，还没干活
    Ready,
    /// 开始干活、还在干
    Work,
    /// 等人确认
    Ask,
    /// 这一轮做完了
    Stop,
    /// 在输入框闲了一阵（Claude Code 闲 60 秒报一次）：还当在干活的，改成做完了
    Idle,
}

/// 钩子报的状态（[`TermInfo::hook`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookState {
    /// 程序启动了，还没干活
    Ready,
    Working,
    /// 等人确认
    Asking,
    /// 一轮做完了
    Done,
}

/// `term.hook` 的参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermHook {
    /// 会话编号（钩子从 `KUAI_TERM` 读）
    pub term: String,
    /// 哪个程序报的（`claude`、`codex`）
    pub program: String,
    pub event: HookEvent,
}

/// 一条归档。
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
    /// 能接着对话的会话号：连着对话的由插件认，没有插件的照程序表找
    /// （[`crate::program::Term::finder`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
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
    /// 列表里写的最后一行：AI 程序的最后一条回复，别的是屏幕上最后一行有字的内容
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// 为这个会话新建的工作树：「继续」时目录删了先按分支建回来
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<crate::worktree::Made>,
    /// 开它的预设（[`TermInfo::start`]）：「继续」、读对话照它的命令（同一个程序的几个账号各用一个预设）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<SessionStart>,
    /// 存下的画面在备用屏上（全屏程序）
    #[serde(default, skip_serializing_if = "is_false")]
    pub full_screen: bool,
    /// 归档时的权限模式（统一的编号）：「继续」时 kuaid 照它开。不知道的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
}

impl Archived {
    /// 程序自己存的对话读得出（`term.transcript`）：记着会话号的，见 [`talk_program`]。
    pub fn talk(&self) -> Option<crate::program::Program> {
        (self.resume.as_ref()).and_then(|_| talk_program(&self.program))
    }

    /// 显示程序自己存的对话、不显示存下的画面，见 [`shows_talk`]。`chat`：选的是看对话。
    pub fn transcript(&self, chat: bool) -> Option<crate::program::Program> {
        self.talk().filter(|_| shows_talk(chat, self.full_screen))
    }

    /// 存下的画面和对话能切换着看，见 [`switches`]。
    pub fn switches(&self) -> bool {
        switches(self.talk().is_some(), self.full_screen)
    }

    /// 从「新建对话」开的：没切过时先显示对话（同 [`TermInfo::start`] 的 `chat`）。
    pub fn chat_first(&self) -> bool {
        self.start.as_ref().is_some_and(|start| start.chat)
    }

    /// 在主机 `host` 上「继续」照的预设：开它的那个（程序对得上的），没记下的照这个程序的预设（`presets` 里的优先）。
    pub fn resume_start(
        &self,
        host: &str,
        presets: &[crate::preset::Preset],
    ) -> Option<SessionStart> {
        let own = (self.start.clone())
            .filter(|start| crate::preset::program_of(&start.command) == self.program);
        own.or_else(|| {
            let program = std::slice::from_ref(&self.program);
            crate::session_name::program_start(host, program, presets)
        })
    }

    /// 为什么归档的，写成字（列表、详情里）；更新的 kuaid 加的原因是 None。
    pub fn reason_text(&self) -> Option<String> {
        Some(match self.reason {
            ArchiveReason::Manual => tr("手动归档").to_string(),
            ArchiveReason::Exited => match self.exit {
                Some(code) if code != 0 => {
                    tf!("程序已退出（退出码 {code}）", code = code.to_string())
                }
                _ => tr("程序已退出").to_string(),
            },
            ArchiveReason::Stopped => tr("常驻进程已停止").to_string(),
            ArchiveReason::Lost => tr("常驻进程意外退出").to_string(),
            ArchiveReason::Other => return None,
        })
    }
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

/// `fs.upload` 的参数。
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
    /// 第一块：传到这个仓库里。为空就是放到 `~/.kuai/drop/` 下
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// 第一块：传到仓库里的哪个路径（相对仓库根，含文件名），此时不看 `name`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// 第一块：`path` 已经有文件时换掉它；为假就失败
    #[serde(default, skip_serializing_if = "is_false")]
    pub overwrite: bool,
    /// 第一块，换掉已有的文件时：传完时它得还是这个样子（上传前看到、用户确认过的），不然不换、
    /// 已收到的删掉。不给是不管。旧版 kuaid 不认，照样换
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<FsExpect>,
}

/// `fs.upload` 每一块的响应。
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

/// `drop.list` 里的一个：发进终端的文件（见 `fs.upload`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropFile {
    pub name: String,
    pub path: String,
    pub size: u64,
    /// 传上来的时刻（Unix 秒）
    pub modified: u64,
}

/// `fs.list` 里的一项。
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
    /// 只读（和 [`FsStat::readonly`] 一样）
    #[serde(default, skip_serializing_if = "is_false")]
    pub readonly: bool,
    /// 权限位（同 [`FsStat::mode`]）
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub mode: u32,
    /// 文件身份（同 [`FsStat::id`]）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub id: u64,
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
    /// 权限位（`st_mode & 0o7777`）：Linux 主机给；Windows 主机不给，0 是不知道
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub mode: u32,
    /// 文件身份：同一路径换成了另一个文件（删掉重建、改名盖掉）就不同。Linux 主机由设备号和
    /// inode 算；Windows 主机只在写入、截断的回音里给。0 是不知道
    #[serde(default, skip_serializing_if = "is_zero")]
    pub id: u64,
    /// 内容的散列（[`crate::files::sum_of`]）：一次读完、整个写完时给。0 是没算
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sum: u64,
}

/// `fs.space` 的结果：目录所在的盘的大小（字节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsSpace {
    pub total: u64,
    /// 当前用户还能用的
    pub free: u64,
}

/// `fs.write` 的参数。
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

/// 打开文件时记下的修改时间、大小和内容的散列，保存时拿来看别人有没有动过。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsExpect {
    pub mtime: u64,
    pub size: u64,
    /// 同 [`FsStat::sum`]：改得一样长、修改时间又放回去的，只有内容看得出来。0 是不比
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sum: u64,
}

impl From<FsStat> for FsExpect {
    fn from(stat: FsStat) -> FsExpect {
        FsExpect {
            mtime: stat.mtime,
            size: stat.size,
            sum: stat.sum,
        }
    }
}

/// `fs.write` 的结果。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FsWritten {
    /// 没写：磁盘上的文件和 `expect` 对不上（别的程序改过，或者删了）
    #[serde(default, skip_serializing_if = "is_false")]
    pub conflict: bool,
    /// 文件现在的情况（写成了是写完以后的，冲突了是磁盘上的）
    pub stat: FsStat,
}

/// `fs.rotate` 的参数：图片 `path` 顺时针转 `turns` 个 90°，存回原处。
///
/// JPEG 只改 EXIF 里的方向，图不重新压缩；PNG、BMP 转像素。别的存不回，见 [`crate::rotate`]。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FsRotate {
    pub repo: String,
    pub path: String,
    /// 1～3
    pub turns: u8,
    /// 看的时候文件的样子：磁盘上的已经不是这样了就不存，结果里 `conflict` 为真
    pub expect: FsExpect,
    /// 只认仓库里的（同 `fs.read` 的）
    #[serde(default, skip_serializing_if = "is_false")]
    pub confine: bool,
}

/// `git.exec` 的结果。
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

/// `dir.list` 的结果：只列目录，不列文件，隐藏目录（以 `.` 开头）也不列。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DirListing {
    /// 规范化后的绝对路径
    pub path: String,
    pub parent: Option<String>,
    /// 这个目录本身是不是仓库
    #[serde(default)]
    pub repo: bool,
    pub items: Vec<DirEntry>,
    /// 这个目录在哪个仓库里（往上找到的第一个有 `.git` 的目录，自己是仓库就是自己）；不在仓库里、
    /// 打开仓库的对话框按它说「将打开其根目录」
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

/// `repo.subrepos` 的结果：仓库目录里面的仓库。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubRepos {
    /// 相对仓库根的路径，用 `/` 分隔，按名字排
    pub repos: Vec<String>,
    /// 目录太多、没找全
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    /// `repos` 里是工作树（`git worktree add` 建的，不是独立的仓库）的那些
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn yes() -> bool {
    true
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

/// 写一条归 `scope` 的消息：`scope` 写在这一行 JSON 的最前面。[`ROOT`] 的和 [`write_message`] 一样。
pub fn write_scoped<W: Write, T: Serialize>(
    w: &mut W,
    scope: Scope,
    header: &T,
    payload: &[u8],
) -> io::Result<()> {
    if scope == ROOT {
        return write_message(w, header, payload);
    }
    write_frame(w, scope, &serde_json::to_string(header)?, payload)
}

/// 写一条没解析的消息（见 [`RawFrame`]）：`line` 是不带 `scope` 的那一行 JSON。
pub fn write_frame<W: Write>(
    w: &mut W,
    scope: Scope,
    line: &str,
    payload: &[u8],
) -> io::Result<()> {
    let line = line.trim();
    match (scope, line.strip_prefix('{')) {
        (ROOT, _) | (_, None) => w.write_all(line.as_bytes())?,
        (_, Some(rest)) => {
            let comma = if rest.trim_start().starts_with('}') {
                ""
            } else {
                ","
            };
            write!(w, "{SCOPE_KEY}{scope}{comma}{rest}")?;
        }
    }
    w.write_all(b"\n")?;
    w.write_all(payload)?;
    w.flush()
}

/// 带 `scope` 的那一行 JSON 的开头。
const SCOPE_KEY: &str = "{\"scope\":";

/// 把 `line` 开头的 `scope` 拿掉，返回它；没有就是 [`ROOT`]。
fn take_scope(line: &mut String) -> Scope {
    let Some(rest) = line.strip_prefix(SCOPE_KEY) else {
        return ROOT;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let Ok(scope) = rest[..digits].parse::<Scope>() else {
        return ROOT;
    };
    // 后面是别的键（逗号），或者这一行只有它
    let end = SCOPE_KEY.len() + digits;
    match rest.as_bytes().get(digits).copied() {
        Some(b',') => line.replace_range(1..=end, ""),
        Some(b'}') => line.replace_range(1..end, ""),
        _ => return ROOT,
    }
    scope
}

/// 一条消息 JSON 那一行最长多少。参数、结果都不大（git 的标准错误、主机列表这些）；坏数据、
/// 不带换行的字节不会让它一直涨。
const MAX_LINE: u64 = 64 << 20;
/// 附带的字节最多多少。大块本来就分块传（64 KiB～4 MiB 一块），整份的 git 输出也到不了这么大。
const MAX_PAYLOAD: u64 = 1 << 30;

/// 对方读得了：那一行 JSON（`line` 字节）、附带的字节（`payload`）都没超过 [`read_message`] 的上限。
/// 超过的发出去对方当坏消息断开连接，同一连接上别的请求、终端都跟着断。
pub fn fits(line: usize, payload: usize) -> bool {
    (line as u64) < MAX_LINE && (payload as u64) <= MAX_PAYLOAD
}

/// 读一条消息和它附带的原始字节；对方正常关闭时返回 None。超过上限的当坏消息，调用方断开连接：
/// 原来按对方报的长度一次分配（报个 1 TiB 进程就因为分配失败退出了），读行也没有上限。
pub fn read_message<R: BufRead, T: DeserializeOwned + Frame>(
    r: &mut R,
) -> Result<Option<(T, Vec<u8>)>> {
    loop {
        match read_scoped(r)? {
            None => return Ok(None),
            Some((ROOT, header, payload)) => return Ok(Some((header, payload))),
            // 不分路的一端不该收到带 `scope` 的：不当成自己的消息
            Some(_) => continue,
        }
    }
}

/// 同 [`read_message`]，另外给出消息归哪个 `scope`。
pub fn read_scoped<R: BufRead, T: DeserializeOwned + Frame>(
    r: &mut R,
) -> Result<Option<(Scope, T, Vec<u8>)>> {
    let mut line = String::new();
    if !read_line(r, &mut line)? {
        return Ok(None);
    }
    let scope = take_scope(&mut line);
    let header: T = parse_line(&line)?;
    let payload = read_payload(r, header.payload_len())?;
    Ok(Some((scope, header, payload)))
}

/// 读一条消息，不解析（见 [`RawFrame`]）；对方正常关闭时返回 None。上限同 [`read_message`]。
pub fn read_frame<R: BufRead>(r: &mut R) -> Result<Option<RawFrame>> {
    /// 只看附带多少字节
    #[derive(Deserialize)]
    struct Len {
        #[serde(default)]
        bytes: u64,
    }
    impl Frame for Len {
        fn payload_len(&self) -> u64 {
            self.bytes
        }
    }
    let mut line = String::new();
    if !read_line(r, &mut line)? {
        return Ok(None);
    }
    let scope = take_scope(&mut line);
    let len: Len = parse_line(&line)?;
    let payload = read_payload(r, len.payload_len())?;
    line.truncate(line.trim_end().len());
    Ok(Some(RawFrame {
        scope,
        line,
        payload,
    }))
}

/// 读主机上启动脚本开口以前的一行：登录时打印的东西（`.bashrc` 之类），不一定是 UTF-8。读到头是 None。
/// 一行最多读 64 KB：很长、不换行的东西不会一直往内存里攒。
pub fn read_greeting<R: BufRead>(r: &mut R) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    (r.by_ref().take(64 << 10)).read_until(b'\n', &mut line)?;
    Ok((!line.is_empty()).then(|| String::from_utf8_lossy(&line).trim_end().to_string()))
}

/// 读下一行不空的；读到头返回 false。
fn read_line<R: BufRead>(r: &mut R, line: &mut String) -> Result<bool> {
    loop {
        line.clear();
        let read = r
            .by_ref()
            .take(MAX_LINE)
            .read_line(line)
            .context(tr("读取消息失败"))?;
        if read == 0 {
            return Ok(false);
        }
        if read as u64 >= MAX_LINE && !line.ends_with('\n') {
            bail!(tr("消息过长"));
        }
        if !line.trim().is_empty() {
            return Ok(true);
        }
    }
}

fn parse_line<T: DeserializeOwned>(line: &str) -> Result<T> {
    serde_json::from_str(line).with_context(|| {
        let shown: String = line.trim().chars().take(200).collect();
        tf!("无法解析消息：{shown}", shown)
    })
}

fn read_payload<R: BufRead>(r: &mut R, len: u64) -> Result<Vec<u8>> {
    if len > MAX_PAYLOAD {
        bail!(tf!("消息附带的数据过大（{len} 字节）", len));
    }
    // 按收到的长，不按报的长一次分配：报得很大又不发的坏消息不占内存
    let mut payload = Vec::with_capacity(len.min(4 << 20) as usize);
    r.by_ref()
        .take(len)
        .read_to_end(&mut payload)
        .context(tr("读取消息数据时连接中断"))?;
    if payload.len() as u64 != len {
        bail!(tr("读取消息数据时连接中断"));
    }
    Ok(payload)
}

/// 读不懂就当没有：以后的版本加的东西认不出，不至于让整份会话列表都读不了（程序认不出的见
/// [`crate::program::Program`] 的反序列化）。
fn lenient<'de, D, T>(de: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = <serde_json::Value as serde::Deserialize>::deserialize(de)?;
    Ok(serde_json::from_value(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 休眠的终端_选的是看对话或画面在备用屏上_读得出的显示对话() {
        let slept = |program: &str, full_screen| TermSlept {
            program: program.into(),
            full_screen,
            ..TermSlept::default()
        };
        assert!(slept("claude", true).transcript(false).is_some());
        assert!(slept("codex", true).transcript(false).is_some());
        assert!(slept("opencode", true).transcript(false).is_some());
        assert!(slept("agy", true).transcript(true).is_none(), "读不出");
        // 主屏上的往回翻得了：照会话选的，两种能切换
        let main = slept("codex", false);
        assert!(main.transcript(false).is_none(), "选的是看终端");
        assert!(main.transcript(true).is_some(), "选的是看对话");
        assert!(main.switches());
        assert!(!slept("codex", true).switches(), "只剩最后一屏，没得切");
        assert!(!slept("agy", false).switches(), "读不出");
    }

    #[test]
    fn 归档的终端_记着会话号的才读得出对话() {
        let archived = Archived {
            program: "claude".into(),
            resume: Some("s1".into()),
            full_screen: true,
            ..Archived::default()
        };
        assert!(archived.transcript(false).is_some());
        assert!(!archived.switches());
        let main = Archived {
            full_screen: false,
            ..archived.clone()
        };
        assert!(main.transcript(false).is_none(), "主屏，选的是看终端");
        assert!(main.transcript(true).is_some(), "主屏，选的是看对话");
        assert!(main.switches());
        let lost = Archived {
            resume: None,
            ..archived.clone()
        };
        assert!(lost.transcript(true).is_none(), "没认出会话号");
        assert!(!lost.switches());
        let chat = Archived {
            start: Some(SessionStart {
                chat: true,
                ..SessionStart::default()
            }),
            ..main.clone()
        };
        assert!(chat.chat_first() && !main.chat_first());
    }

    #[test]
    fn 归档继续照开它的预设_程序对不上或没记下的照程序找() {
        let start = |command: &str| SessionStart {
            name: "Claude B".into(),
            command: command.into(),
            ..SessionStart::default()
        };
        let info = Archived {
            program: "claude".into(),
            start: Some(start("KUAI_PROGRAM=claude claude-b")),
            ..Archived::default()
        };
        assert_eq!(
            info.resume_start("", &[]).map(|start| start.command),
            Some("KUAI_PROGRAM=claude claude-b".into())
        );
        // 开的是 shell，后来在里面运行了 Claude Code
        let shell = Archived {
            start: Some(start("pwsh")),
            ..info.clone()
        };
        assert_eq!(
            shell.resume_start("", &[]).map(|start| start.command),
            Some("claude".into())
        );
        let old = Archived {
            start: None,
            ..info
        };
        assert_eq!(
            old.resume_start("", &[]).map(|start| start.command),
            Some("claude".into())
        );
    }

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
        assert!(format!("{err:#}").contains(tr("读取消息数据时连接中断")));
        // 一直不换行
        let long = vec![b'x'; MAX_LINE as usize + 10];
        let mut reader = io::BufReader::new(&long[..]);
        let err = read_message::<_, Response>(&mut reader).unwrap_err();
        assert!(format!("{err:#}").contains(tr("消息过长")));
    }

    #[test]
    fn 带_scope_的消息_写在最前面_读的时候拿掉() {
        let mut buf = Vec::new();
        let request = Request {
            id: 3,
            method: "term.input".into(),
            params: serde_json::json!({ "term": "t1" }),
            bytes: 2,
        };
        write_scoped(&mut buf, 5, &request, b"ls").unwrap();
        write_scoped(&mut buf, ROOT, &request, b"ok").unwrap();
        let both = buf.len();
        // 什么都没有的一行
        write_frame(&mut buf, u64::MAX, "{}", b"").unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.starts_with(r#"{"scope":5,"id":3,"#), "{text}");
        assert!(text.contains("ls{\"id\":3,"), "{text}");
        assert!(
            text.ends_with("ok{\"scope\":18446744073709551615}\n"),
            "{text}"
        );

        let mut reader = io::BufReader::new(&buf[..]);
        let (scope, got, payload) = read_scoped::<_, Request>(&mut reader).unwrap().unwrap();
        assert_eq!((scope, got.id, &payload[..]), (5, 3, &b"ls"[..]));
        let (scope, _, payload) = read_scoped::<_, Request>(&mut reader).unwrap().unwrap();
        assert_eq!((scope, &payload[..]), (ROOT, &b"ok"[..]));
        let empty = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!((empty.scope, empty.line.as_str()), (u64::MAX, "{}"));
        assert!(read_scoped::<_, Response>(&mut reader).unwrap().is_none());

        // 不分路的一端：带 scope 的不当成自己的
        let mut reader = io::BufReader::new(&buf[..both]);
        let (_, payload) = read_message::<_, Request>(&mut reader).unwrap().unwrap();
        assert_eq!(payload, b"ok");
        assert!(read_message::<_, Request>(&mut reader).unwrap().is_none());
    }

    #[test]
    fn 不解析的消息_换一个_scope_原样转出去() {
        let mut buf = Vec::new();
        let response = Response {
            id: 9,
            chunk: true,
            bytes: 3,
            ..Default::default()
        };
        write_scoped(&mut buf, 7, &response, b"a\nb").unwrap();
        write_message(&mut buf, &response, b"xyz").unwrap();
        let mut reader = io::BufReader::new(&buf[..]);
        let first = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(first.scope, 7);
        assert_eq!(first.line, r#"{"id":9,"chunk":true,"bytes":3}"#);
        assert_eq!(first.payload, b"a\nb");
        let second = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!((second.scope, &second.line), (ROOT, &first.line));
        assert!(read_frame(&mut reader).unwrap().is_none());

        // 7 号的转成对面的 2 号，不带号的转成 4 号
        let mut out = Vec::new();
        write_frame(&mut out, 2, &first.line, &first.payload).unwrap();
        write_frame(&mut out, 4, &second.line, &second.payload).unwrap();
        write_frame(&mut out, ROOT, &first.line, &first.payload).unwrap();
        let mut reader = io::BufReader::new(&out[..]);
        for (scope, bytes) in [(2, &b"a\nb"[..]), (4, b"xyz"), (ROOT, b"a\nb")] {
            let (got, header, payload) = read_scoped::<_, Response>(&mut reader).unwrap().unwrap();
            assert_eq!((got, header.id, &payload[..]), (scope, 9, bytes));
        }
        // 报的长度和上限照样管
        let forged = b"{\"scope\":1,\"id\":1,\"bytes\":1099511627776}\nab".to_vec();
        assert!(read_frame(&mut io::BufReader::new(&forged[..])).is_err());
    }

    #[test]
    fn scope_不在最前面的不认() {
        for line in [
            r#"{"id":1,"scope":5}"#,
            r#"{ "scope":5,"id":1}"#,
            r#"{"scope":x,"id":1}"#,
            r#"{"scope":5"#,
        ] {
            let mut owned = line.to_string();
            assert_eq!(take_scope(&mut owned), ROOT, "{line}");
            assert_eq!(owned, line);
        }
        let mut line = r#"{"scope":12,"id":1}"#.to_string();
        assert_eq!(take_scope(&mut line), 12);
        assert_eq!(line, r#"{"id":1}"#);
    }

    #[test]
    fn 握手的参数_不连别的主机时和原来一样() {
        let ask = HelloAsk {
            api: API,
            client: "kuai/2.1.0".into(),
            lang: "zh-CN".into(),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"api":1,"client":"kuai/2.1.0","lang":"zh-CN"}"#
        );
        let ask: HelloAsk =
            serde_json::from_str(r#"{"api":1,"host":"s1>s2","quiet":true}"#).unwrap();
        assert_eq!((ask.host.as_str(), ask.quiet), ("s1>s2", true));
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

/// `ssh.key.scan` 的结果：各台 `~/.ssh` 里的私钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyScan {
    #[serde(default)]
    pub machines: Vec<ScannedMachine>,
}

/// 一台主机 `~/.ssh` 里的私钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedMachine {
    /// 名单里的 id；空的是这台
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub keys: Vec<SshKey>,
}
