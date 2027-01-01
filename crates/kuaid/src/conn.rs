//! 服务一个客户端：读它的请求，执行，把结果放进它的发送队列。
//!
//! 常驻时每条链路（一条 ssh 连接经转接程序接进来）一个线程跑 [`serve`]；`--stdio` 时就一个。一条链路
//! 通常就是一个客户端；别的电脑的 kuaid 连过来时，它那边的各个客户端共用这一条，各开一个虚拟连接
//! （`scope.open`），在这里各是一个 [`Conn`]。
//! 终端会话不属于哪个客户端，记在 [`Shared`] 里，客户端断开时只是从会话上断开。

use crate::sync::LockExt as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::events::{Subscribe, Topic};
use fr_core::exec::{self, Killer, OnStderr};
use fr_core::i18n::{Lang, tr};
use fr_core::protocol::{
    self, ARCHIVE_TERM, ApiError, Ask, DaemonInfo, DaemonStatus, ErrorCode, FilePut, FsWrite,
    GitResult, Hello, HelloAsk, HostForward, HostSecret, HostSecretSet, HostTest, LogAsk, LogLines,
    Request, Response, Scope, ScopeOpen, SecretKind, SessionStart, SshOpen, SystemAsk, SystemInfo,
    TermCapture, TermKeys, TermOpen, TermOpened, TermSend, method as m,
};
use fr_core::store::{Server, Store};
use fr_core::tf;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::VERSION;
use crate::archive::Archive;
use crate::dial::link::{Down, Sink};
use crate::dial::{Abort, Front, Hosts, Local, Tunnel};
use crate::events::Events;
use crate::files::{self, Uploads};
use crate::native::caller::{self, Person, Progress};
use crate::out::{Outbox, Wire};
use crate::relay::{Login, Relays};
use crate::secrets::Secrets;
use crate::tasks::Tasks;
use crate::term::{Caller, Registry, Size};
use crate::workspaces::Workspaces;

mod dispatch;
mod hosts;
mod oneshot;
mod requests;
pub use requests::TermSource;
mod shared;
mod start;
mod talks;
mod targets;
use dispatch::handle;
pub(crate) use hosts::link_within;
#[cfg(test)]
pub(crate) use hosts::touch;
use hosts::{
    connect_host, forward_host, host_secret, net_open, open_ssh, reach_host, relay_reach,
    sftp_request, ssh_forward_request, ssh_import_request, ssh_key_request, ssh_load_request,
    ssh_pair_request, system_uses, system_watch, test_host,
};
pub(crate) use requests::refind_git;
use requests::{
    agent_request, archive_session, daemon_log, export_chat, fs_request, git_version, made_of,
    open_scope, repo_request, simple, sleep_session, start_git, subscribe, term_env, term_open,
    term_params, term_request, term_transcript, wait_operation, worktree_after, worktree_busy,
    worktree_request,
};

use start::handoff_text;
pub(crate) use start::{ChatMore, chat_open_native, term_open_native};

/// 密码请求最多等用户这么久
const ASK_TIMEOUT: Duration = Duration::from_secs(600);

/// 只有常驻进程能做的事。
pub trait Control: Send + Sync {
    /// 原地换成 `exe` 这个程序。成功的话不返回（进程已经换了），返回的是失败的原因。
    fn upgrade(&self, shared: &Shared, exe: &str) -> anyhow::Error;
    /// 结束所有终端会话并退出。
    fn shutdown(&self, shared: &Shared) -> !;
    /// 记下一条 ssh 连接转发过来的 ssh-agent 套接字；返回终端里的 shell 该用的地址。
    fn auth_sock(&self, path: &str) -> Option<String>;
}

/// 所有客户端共用的东西。
pub struct Shared {
    pub terms: Registry,
    conns: Mutex<HashMap<u64, Arc<Conn>>>,
    next_conn: AtomicU64,
    control: Option<Box<dyn Control>>,
    /// 装在哪个目录里（`<版本>-<哈希>`）
    pub build: String,
    /// 客户端传上来的文件放在哪
    pub drop_dir: PathBuf,
    /// 这台电脑保存的仓库列表和工作区
    pub workspaces: Workspaces,
    /// 定时任务，存在仓库列表旁边
    pub tasks: Tasks,
    /// 归档的会话
    pub archive: Archive,
    /// 终端里的 AI 程序连着的对话（原生会话）
    pub native: crate::native::Native,
    /// 远程页开着的端口转发
    pub forwards: crate::sshx::forward::Forwards,
    /// 到名单里各台主机的链路
    pub hosts: Arc<Hosts>,
    /// 名单里的主机存着的密码、口令
    pub secrets: Arc<Secrets>,
    /// 订阅（`events.subscribe`）
    pub events: Arc<Events>,
    /// 有人订阅的仓库（主题 `repo`）
    pub repos: Arc<crate::repo::Repos>,
    /// 慢操作（`operation.*`）
    pub operations: crate::operation::Operations,
    /// 额度用完停下的会话，重置后替人继续
    pub go_on: crate::go_on::GoOns,
    /// 会话之间互发的消息
    pub mail: crate::mail::Mail,
    /// AI 干活时不让电脑睡眠
    pub awake: crate::awake::Awake,
    /// 远程页的数据和名单里各台主机同步
    pub replica: crate::replica::Replicator,
    /// 这台自己报的：地址、SSH 服务
    pub facts: crate::facts::Told,
    /// 名单里的哪几台能登录这台
    pub let_in: crate::let_in::LetIn,
    /// 插件列出来的主机
    pub sources: crate::sources::Sources,
    /// 问过是什么系统的 SSH 主机
    pub ssh_asked: crate::sshx::system::Asked,
    /// 网页访问（内置的网关）
    pub web: Arc<crate::web::Web>,
    /// 最近一次有客户端连着的时间：闲了多久从它算
    last_busy: Mutex<Instant>,
    /// 这个程序什么时候开始运行的
    started: Instant,
}

/// 一个连着的客户端。
pub struct Conn {
    id: u64,
    out: Outbox,
    /// 还在跑的请求（git、ssh、跟着日志），按请求编号记，取消时停下
    running: Mutex<HashMap<u64, Stop>>,
    /// 问了客户端、还没答的，按询问的编号记：引起它的请求、答复交给谁
    asks: Mutex<HashMap<u64, (u64, mpsc::Sender<Option<String>>)>>,
    /// 正在开的终端（`term.open` 的请求编号）：取消了的去掉，开好时不在了的马上断开
    opening: Mutex<HashSet<u64>>,
    /// 正在替它向密钥来源取几个密码：同等着回答一样，不算进连接的时限
    fetching: AtomicU32,
    next_ask: AtomicU64,
    /// 这条 ssh 连接转发过来的 ssh-agent 套接字（链路上的虚拟连接和链路共用一份）
    auth_sock: Arc<Mutex<Option<String>>>,
    /// 是在别的连接的链路上开的虚拟连接
    scoped: bool,
    /// 链路自己的连接上开过虚拟连接：它是别的电脑的 kuaid，不算客户端
    carrier: AtomicBool,
    /// 正在传上来的文件；连接断开时没传完的跟着删掉
    uploads: Mutex<Uploads>,
    /// 替它连这台电脑配置的服务器的 ssh，断开时跟着结束
    relays: Arc<Relays>,
    /// 客户端握手（`hello`）时说的语言：回给它的错误、提示照这个写；没说的用 kuaid 自己的
    lang: Mutex<Option<Lang>>,
    /// 客户端握手时报的程序和版本（`kuai/2.6.0`）：旧客户端改任务时留下它不认得的字段
    client: Mutex<String>,
    /// 连过来的是哪台主机的 kuaid（[`HelloAsk::from`]）；客户端是空的
    from: Mutex<String>,
    /// 同一个文件的 `fs.pwrite` 排着队做（见 [`Writes`]）
    writes: Arc<Writes>,
    /// 远程页「文件」用的 SFTP 连接，断开时跟着结束
    sftp: Arc<crate::sshx::sftp::Pool>,
    /// 把这条链路挂断（虚拟连接的什么也不做）
    hangup: Hangup,
    /// 这条连接通到别的主机（握手带了 `host`）
    via: Mutex<Via>,
    /// 经转接程序来的：它报过 `bridge.agent`。经 ssh 来的，和本机 Kuai 起的都是（链路上的虚拟连接
    /// 和链路共用一份）
    bridged: Arc<AtomicBool>,
    /// 连上来的进程（Windows 上直接连上来的才有，见 [`Peer`]）
    #[cfg_attr(not(windows), allow(dead_code))]
    peer: Option<Arc<Peer>>,
    /// 请求从哪个进程来：直接连上来的是它自己，链路上的虚拟连接是链路连上来的那个（转接程序）
    #[cfg_attr(not(windows), allow(dead_code))]
    origin: Option<Arc<Peer>>,
    /// 网页来的：是哪个登录着的浏览器
    browser: std::sync::OnceLock<String>,
}

/// 直接连上来的那个进程（Windows 上的本机通道；经转接的是转接程序）。
pub struct Peer {
    /// 它是不是以管理员身份（提权）运行的；要在读到它发的东西以后问
    #[cfg_attr(not(windows), allow(dead_code))]
    pub elevated: Box<dyn Fn() -> bool + Send + Sync>,
    /// 它在桌面会话里（不是经 sshd 来的）：弹得出 UAC
    #[cfg_attr(not(windows), allow(dead_code))]
    pub interactive: bool,
    /// 进程号；认不出是 None
    pub pid: Option<u32>,
}

/// 把一条链路挂断：两头都读到结尾。
type Hangup = Arc<dyn Fn() + Send + Sync>;

/// 一条连接通没通到别的主机。
enum Via {
    No,
    /// 通着：之后这条连接上的消息都原样转过去
    Open(Arc<Tunnel>),
    /// 客户端已经断开了：这以后拨好的不要
    Gone,
}

/// 取消（`cancel`、客户端断开）时怎么停下一个在跑的请求。
#[derive(Clone)]
enum Stop {
    /// 它启动的进程：杀掉
    Kill(Killer),
    /// 自己的线程：看到标记就退出
    Flag(Arc<AtomicBool>),
    /// 正在连别的主机：结束它的 ssh
    Abort(Arc<Abort>),
}

impl Stop {
    fn stop(&self) {
        match self {
            Stop::Kill(killer) => killer.kill(),
            Stop::Flag(flag) => flag.store(true, Ordering::Relaxed),
            Stop::Abort(abort) => abort.fire(),
        }
    }
}

/// 同一个文件的 `fs.pwrite` 按收到的先后做。别的文件请求各在各的线程里做（主机上的文件
/// 操作卡住时不挡别的），同一个文件的写入要是也那样，先后会乱：映射盘上连着追加的两段，后发的可能
/// 先写到末尾。按仓库加路径排队，一个文件一个线程，队里空了线程就结束。
#[derive(Default)]
struct Writes(Mutex<HashMap<String, std::collections::VecDeque<Job>>>);

type Job = Box<dyn FnOnce() + Send>;

impl Writes {
    fn push(self: &Arc<Self>, key: String, job: Job) {
        let mut queues = self.0.locked();
        if let Some(queue) = queues.get_mut(&key) {
            queue.push_back(job);
            return;
        }
        queues.insert(key.clone(), Default::default());
        drop(queues);
        let writes = self.clone();
        std::thread::spawn(move || {
            let mut next = Some(job);
            while let Some(job) = next.take() {
                job();
                let mut queues = writes.0.locked();
                next = queues.get_mut(&key).and_then(|queue| queue.pop_front());
                if next.is_none() {
                    queues.remove(&key);
                }
            }
        });
    }
}

/// 在新线程里做：慢的请求不堵着这条连接上的后续请求。线程里写的错误、提示照发请求的客户端的语言。
pub(crate) fn spawn(job: impl FnOnce() + Send + 'static) {
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        job();
    });
}

/// 请求的发起人：插件做到一半要问的、报进度的都到他那里（见 [`crate::native::caller`]）。
struct Asker {
    conn: std::sync::Weak<Conn>,
    request: u64,
    /// 要不要进度（参数里有 `"progress": true`）
    progress: bool,
}

impl Person for Asker {
    fn ask(&self, form: protocol::AskForm) -> Option<String> {
        self.conn.upgrade()?.put(Ask {
            request: self.request,
            kind: protocol::AskKind::Form,
            prompt: form.title.clone(),
            form: Some(Box::new(form)),
            ..Ask::default()
        })
    }

    fn progress(&self, progress: &Progress) {
        let Some(conn) = self.conn.upgrade().filter(|_| self.progress) else {
            return;
        };
        let chunk = Response {
            id: self.request,
            chunk: true,
            result: Some(json!({ "progress": progress })),
            ..Default::default()
        };
        conn.out.push_latest(self.request, &chunk, &[]);
    }
}

/// 一个要交给插件做的请求：插件知道是哪一端发起的、问得到他；取消、断开时请插件停手。
struct Called {
    conn: Arc<Conn>,
    request: u64,
    caller: caller::Caller,
}

impl Called {
    fn new(conn: &Arc<Conn>, request: u64, params: &Value) -> Called {
        let stopped = Arc::new(AtomicBool::new(false));
        (conn.running.locked()).insert(request, Stop::Flag(stopped.clone()));
        Called {
            conn: conn.clone(),
            request,
            caller: conn.caller_of(request, stopped, params["progress"] == true),
        }
    }

    /// 把 `job` 包成替这个请求做的；在哪个线程里做由调用的人定。
    fn wrap<T>(self, job: impl FnOnce() -> T) -> impl FnOnce() -> T {
        move || {
            let _caller = caller::scoped(Some(self.caller));
            let done = job();
            self.conn.running.locked().remove(&self.request);
            self.conn.unask(self.request);
            done
        }
    }

    /// 同 [`spawn`]，替这个请求做。
    fn spawn(self, job: impl FnOnce() + Send + 'static) {
        spawn(self.wrap(job));
    }
}

/// 参数读不出来。
fn bad(err: serde_json::Error) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)).into()
}

/// `term.open` 给了程序和参数（[`TermOpen::argv`]）：按这个终端开的 shell 加引号拼成一行，当作要替
/// 用户输入的命令。拼不了的（见 [`fr_core::task::Shell::argv_line`]）报错，不开终端。
///
/// 没说从哪个预设开的（[`TermOpen::start`]），命令运行的又是 AI 程序：也记下这条命令，恢复、「继续」、重启照它开
/// （[`fr_core::preset::reopen_command`]），不去找 PATH 里同名的那个；名字、图标同手动运行的，照 `presets`。
fn argv_launch(
    mut params: TermOpen,
    presets: impl FnOnce() -> Vec<fr_core::preset::Preset>,
) -> Result<TermOpen> {
    // 记下的写法同预设的命令：引号照这种 shell 的，前面不带它的调用运算符（输入时再加）
    let mut own = params
        .launch
        .as_ref()
        .map(|first| first.launch.command.clone());
    if !params.argv.is_empty() {
        let shell = crate::tasks::shell_kind(&params.shell);
        let refused = |word: String| {
            ApiError::new(
                ErrorCode::BadRequest,
                tf!(
                    "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                    word = word
                ),
            )
        };
        let argv = std::mem::take(&mut params.argv);
        let command = shell.argv_line(&argv).map_err(refused)?;
        own = Some(shell.args_line(&argv).map_err(refused)?);
        params.launch = Some(fr_core::protocol::TermLaunch {
            launch: fr_core::task::Launch {
                command,
                prompt: fr_core::task::PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            prompt: String::new(),
            repo_vars: false,
        });
    }
    if let (None, Some(command)) = (&params.start, own)
        && let Some(program) = fr_core::program::Program::of_command(&command)
        && let Some(command) = fr_core::preset::reopen_command(program, &command)
    {
        let start = fr_core::session_name::program_start("", &[program.bin().into()], &presets());
        params.start = Some(SessionStart {
            command: command.clone(),
            runner: None,
            ..start.unwrap_or_else(|| SessionStart::command(&command))
        });
    }
    Ok(params)
}

/// 新开终端要输入的命令里的仓库变量（[`fr_core::protocol::TermLaunch::repo_vars`]）照 `params.cwd`
/// 所在的仓库、这个终端开的 shell 换掉。值没法安全引用（cmd 里的引号、百分号）报错，不开终端。
fn repo_vars_launch(params: &mut TermOpen, store: &Store) -> Result<()> {
    let Some(first) = params.launch.as_mut().filter(|first| first.repo_vars) else {
        return Ok(());
    };
    first.repo_vars = false;
    if !fr_core::preset::repo_vars_in(&first.launch.command) {
        return Ok(());
    }
    let vars = crate::repo::vars_at(&params.cwd, store);
    let shell = crate::tasks::shell_kind(&params.shell);
    first.launch.command = fr_core::preset::expand(&first.launch.command, &vars, shell)
        .map_err(|err| ApiError::new(ErrorCode::BadRequest, err))?;
    Ok(())
}

/// 缺了这个参数，或者它不对。
fn bad_param(name: &str) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{name}", name = name)).into()
}

/// 必填的字符串参数：缺了、为空都回 `bad_request`。
fn required(params: &Value, name: &str) -> Result<String> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| bad_param(name))
}

/// 升级、搬家、结束只有常驻进程做得了（`--stdio` 起的不行）。
fn not_resident() -> anyhow::Error {
    ApiError::new(ErrorCode::Unsupported, tr("kuaid 未以常驻进程方式运行")).into()
}

/// kuaid 自己的路径：转接、SSH 的辅助程序都是它。
fn own_exe() -> Result<PathBuf> {
    crate::exe().context(tr("无法确定 kuaid 路径"))
}

/// 要的东西不在了。
fn gone(message: &str) -> anyhow::Error {
    ApiError::not_found(message)
}

/// 以 root 运行。
fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: 没有参数，只读进程的有效用户
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    false
}

/// 没有这个方法。
fn unknown(method: &str) -> anyhow::Error {
    ApiError::new(
        ErrorCode::UnknownMethod,
        tf!("未知方法：{method}", method = method),
    )
    .into()
}

/// `hello`：主版本对得上才往下走。没说主版本的、主版本不同的都回 `unsupported`（1.x 的 Kuai 见
/// [`legacy::hello`]）。
fn hello(shared: &Shared, ask: &HelloAsk) -> Result<Value> {
    if ask.api == 0 {
        bail!(ApiError::new(
            ErrorCode::Unsupported,
            tf!(
                "主机 kuaid {version}。请将 Kuai 更新至 2.0 或更高版本。",
                version = VERSION
            )
        ));
    }
    if ask.api != protocol::API {
        let message = match ask.api > protocol::API {
            true => tf!(
                "主机 kuaid {version} 低于客户端版本。请更新 kuaid。",
                version = VERSION
            ),
            false => tf!(
                "主机 kuaid {version} 高于客户端版本。请更新客户端。",
                version = VERSION
            ),
        };
        bail!(
            ApiError::new(ErrorCode::Unsupported, message).with_details(json!({
                "api": protocol::API,
            }))
        );
    }
    Ok(serde_json::to_value(Hello {
        api: protocol::API,
        capabilities: protocol::CAPABILITIES
            .iter()
            // 保存 Windows 密码只有 Windows 上有
            .filter(|name| cfg!(windows) || **name != protocol::CAP_LOGON)
            .map(|name| name.to_string())
            .collect(),
        version: VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        git: git_version(),
        home: crate::dirs::home(),
        build: shared.build.clone(),
        daemon: shared.control.is_some(),
        machine: shared.workspaces.machine().to_string(),
        codes: shared.workspaces.codes(),
        root: running_as_root(),
        shell: crate::term::default_shell(),
        programs: shared.native.hosted(),
        clock: Some(crate::clock::now().clock),
    })?)
}

impl Conn {
    /// 这条连接上的 `request` 号请求要接终端。
    fn caller(&self, request: u64) -> Caller {
        Caller {
            conn: self.id,
            request,
        }
    }

    fn send(&self, response: &Response, payload: &[u8]) {
        self.out.send(response, payload);
    }

    fn reply(&self, id: u64, result: Result<Value>) {
        let response = match result {
            Ok(result) => Response {
                id,
                result: Some(result),
                ..Default::default()
            },
            Err(err) => Response {
                id,
                error: Some(ApiError::from_anyhow(&err)),
                ..Default::default()
            },
        };
        self.send(&response, &[]);
    }

    /// 同 [`Self::reply`]，后面跟着原始字节。
    fn reply_with(&self, id: u64, result: Result<(Value, Vec<u8>)>) {
        match result {
            Ok((result, bytes)) => {
                let response = Response {
                    id,
                    result: Some(result),
                    bytes: bytes.len() as u64,
                    ..Default::default()
                };
                self.send(&response, &bytes);
            }
            Err(err) => self.reply(id, Err(err)),
        }
    }

    /// 这个客户端的 git 进程多带的环境变量：标出是谁的（要密码时知道去问谁），
    /// 带上它那条 ssh 连接转发过来的 ssh-agent。
    fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![(
            fr_core::askpass::TAG_ENV.to_string(),
            format!("c{}", self.id),
        )];
        if let Some(sock) = self.auth_sock.locked().clone() {
            env.push(("SSH_AUTH_SOCK".into(), sock));
        }
        env
    }

    /// 请求 `request` 的发起人；`stopped` 是取消了、断开了的标记。
    fn caller_of(
        self: &Arc<Self>,
        request: u64,
        stopped: Arc<AtomicBool>,
        progress: bool,
    ) -> caller::Caller {
        caller::Caller {
            client: fr_core::offers::Client::of(&self.client.locked()),
            person: Arc::new(Asker {
                conn: Arc::downgrade(self),
                request,
                progress,
            }),
            stopped,
        }
    }

    /// 替这个客户端去连主机：到返回的这个值被丢掉为止，这个线程上问插件的照它填。`quiet` 时没人在场。
    fn dialing(self: &Arc<Self>, request: u64, abort: &Abort, quiet: bool) -> caller::Scoped {
        caller::scoped(Some(match quiet {
            true => caller::Caller::nobody(abort.flag()),
            false => self.caller_of(request, abort.flag(), false),
        }))
    }

    /// 替这个客户端去登录主机（连接、测试连接）时的那一头：`request` 是引起的请求，提问、进度带它的
    /// 编号；`abort` 停下它。许问人、不带安装包，要改的自己改。
    fn front<'a>(self: &Arc<Self>, request: u64, abort: &'a Abort) -> Front<'a> {
        let (progress, asking, asker) = (self.clone(), self.clone(), self.clone());
        Front {
            ask: Arc::new(move |ask| asker.put(Ask { request, ..ask })),
            conn: self.id,
            request,
            quiet: false,
            attach: false,
            start: false,
            bundle: None,
            env: self.env(),
            abort,
            progress: Arc::new(move |event| {
                let chunk = Response {
                    id: request,
                    chunk: true,
                    result: Some(json!(event)),
                    ..Default::default()
                };
                progress.out.push(&chunk, &[]);
            }),
            asking: Arc::new(move || {
                asking.fetching.load(Ordering::Relaxed) > 0 || !asking.asks.locked().is_empty()
            }),
        }
    }

    /// 问这个客户端要密码，等它回答。`asked` 里是引起这次提问的请求、登录的是哪台主机、是不是
    /// 答错了再问。
    fn ask(&self, asked: &crate::sshx::answers::Asked, prompt: &str) -> Option<String> {
        let ask = Ask::new(0, asked.request, prompt);
        self.put(Ask {
            server: Some(asked.host.clone()).filter(|host| !host.is_empty()),
            host: ask
                .host
                .or(Some(asked.jump.clone()).filter(|name| !name.is_empty())),
            retry: asked.retry,
            ..ask
        })
    }

    /// 把一句话（`ask`，编号由这里编）问这个客户端，等它回答。
    fn put(&self, ask: Ask) -> Option<String> {
        let id = self.next_ask.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.asks.locked().insert(id, (ask.request, tx));
        let ask = Response {
            ask: Some(Ask { id, ..ask }),
            ..Default::default()
        };
        self.out.push(&ask, &[]);
        // 客户端断开、引起它的请求取消了或做完了，登记的那一头被丢掉，这里马上返回
        let answer = rx.recv_timeout(ASK_TIMEOUT).ok().flatten();
        self.asks.locked().remove(&id);
        answer
    }

    /// `request` 不做了、做完了：它名下没答的不等了，客户端已经把框收掉。
    fn unask(&self, request: u64) {
        self.asks.locked().retain(|_, (by, _)| *by != request);
    }

    /// 杀掉它正在跑的 git，结束替它连服务器的 ssh。
    fn kill_git(&self) {
        for running in self.running.locked().values() {
            running.stop();
        }
        self.relays.kill_all();
    }
}

#[derive(Deserialize)]
struct GitParams {
    repo: String,
    args: Vec<String>,
    #[serde(default)]
    stream: bool,
    /// 标准错误也一块块发回去（要同时开 `stream`）
    #[serde(default)]
    progress: bool,
}

#[derive(Deserialize)]
struct StateApply {
    ops: Vec<fr_core::store::Op>,
    /// 改之前看到的修订号（[`fr_core::store::Store::version`]）：对不上说明别处改过了，整串不做
    #[serde(default)]
    rev: Option<u64>,
}

#[derive(Deserialize)]
struct TaskApply {
    ops: Vec<fr_core::tasks::TaskOp>,
}

#[derive(Deserialize)]
struct RelayOpen {
    /// 这台电脑配置的服务器的 id
    server: String,
    /// 在那台服务器上执行的命令
    command: String,
    /// 不许问人（客户端在后台自己重连）：要密码、要确认主机密钥就失败
    #[serde(default)]
    quiet: bool,
    /// 用密钥登录的那几台不用知道的口令（只用公钥认证被拒绝以后客户端再来的那次）
    #[serde(default)]
    plain: bool,
}

#[derive(Deserialize)]
struct TermParams {
    term: String,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
    /// 只看：不改会话的大小
    #[serde(default)]
    watch: bool,
    /// `term.resize`：只在这一头看着时有效，它不看了改回原来的大小（手机）
    #[serde(default)]
    hold: bool,
}

/// 一个客户端装的仓库监听，按请求编号记。
type Watchers = HashMap<u64, fr_core::watch::Watcher>;

impl Conn {
    /// 新来一个客户端：`out` 是发给它的队列。`link` 是它所在链路自己的连接（虚拟连接才有），
    /// `hangup` 把它的链路挂断。
    fn join(shared: &Shared, out: Outbox, link: Option<&Conn>, hangup: Hangup) -> Arc<Conn> {
        Self::join_peer(shared, out, link, hangup, None)
    }

    /// 同 [`Self::join`]，带着连上来的进程（`peer`，链路上的虚拟连接没有）。
    fn join_peer(
        shared: &Shared,
        out: Outbox,
        link: Option<&Conn>,
        hangup: Hangup,
        peer: Option<Arc<Peer>>,
    ) -> Arc<Conn> {
        let conn = Arc::new(Conn {
            id: shared.next_conn.fetch_add(1, Ordering::Relaxed),
            out,
            running: Mutex::default(),
            asks: Mutex::default(),
            opening: Mutex::default(),
            fetching: AtomicU32::new(0),
            next_ask: AtomicU64::new(1),
            auth_sock: link.map_or_else(Arc::default, |link| link.auth_sock.clone()),
            scoped: link.is_some(),
            carrier: AtomicBool::new(false),
            uploads: Mutex::new(Uploads::new(shared.drop_dir.clone())),
            relays: Arc::default(),
            lang: Mutex::default(),
            client: Mutex::default(),
            from: Mutex::default(),
            writes: Arc::default(),
            sftp: Arc::default(),
            hangup,
            via: Mutex::new(Via::No),
            bridged: link.map_or_else(Arc::default, |link| link.bridged.clone()),
            origin: peer
                .clone()
                .or_else(|| link.and_then(|link| link.origin.clone())),
            peer,
            browser: Default::default(),
        });
        shared.conns.locked().insert(conn.id, conn.clone());
        shared.sources.poke();
        conn
    }

    /// 添加手机时谁能替没提权的常驻进程写公钥（见 `pair::Origin`）。
    fn pair_origin(&self) -> crate::pair::Origin {
        #[cfg(windows)]
        if let Some(origin) = &self.origin {
            return crate::pair::Origin {
                elevated: (origin.elevated)(),
                interactive: origin.interactive,
            };
        }
        crate::pair::Origin::default()
    }

    /// 发请求的这一头（保存 Windows 密码时看，见 `logon`）。
    #[cfg(windows)]
    fn requester(&self) -> crate::logon::Requester<'_> {
        fn never() -> bool {
            false
        }
        let elevated: &dyn Fn() -> bool = match &self.peer {
            Some(peer) => &*peer.elevated,
            None => &never,
        };
        crate::logon::Requester {
            bridged: self.bridged.load(Ordering::Relaxed),
            interactive: self.peer.as_ref().is_some_and(|peer| peer.interactive),
            elevated,
        }
    }

    /// 客户端断开了：它的 git 杀掉、监听停掉、等着的密码请求当作取消；终端会话留着。
    fn leave(&self, shared: &Shared, watchers: Watchers) {
        self.kill_git();
        // 通到别的主机的：那头的虚拟连接关掉
        if let Via::Open(tunnel) = std::mem::replace(&mut *self.via.locked(), Via::Gone) {
            tunnel.close();
        }
        self.sftp.close();
        crate::sshx::answers::drop_conn(self.id);
        // 这条链路转发过 ssh-agent：固定地址可能正指着它，改指到别的还连着、也转发了的连接上
        if !self.scoped
            && self.auth_sock.locked().is_some()
            && let Some(control) = &shared.control
        {
            let other = shared
                .conns
                .locked()
                .values()
                .filter(|other| !Arc::ptr_eq(&other.auth_sock, &self.auth_sock))
                .find_map(|other| other.auth_sock.locked().clone());
            if let Some(sock) = other {
                control.auth_sock(&sock);
            }
        }
        drop(watchers);
        shared.events.leave(self.id, None);
        shared.repos.tidy();
        shared.terms.detach(self.id, None);
        shared.native.unwatch(self.id, None);
        self.asks.locked().clear();
        let left = {
            let mut conns = shared.conns.locked();
            conns.remove(&self.id);
            conns.len()
        };
        // 没有客户端连着了：连主机时输入过、没保存的密码不留
        if left == 0 {
            shared.hosts.forget_typed();
        }
        *shared.last_busy.locked() = Instant::now();
        self.out.close();
    }

    /// 这条连接通到的主机（握手带了 `host`、已经接通）。
    fn tunnel(&self) -> Option<Arc<Tunnel>> {
        match &*self.via.locked() {
            Via::Open(tunnel) => Some(tunnel.clone()),
            Via::No | Via::Gone => None,
        }
    }
}

/// 服务一条链路，直到它断开（`reader` 读到头）：链路自己的连接，和在它上面开的虚拟连接。
/// `hangup` 把这条链路挂断（两头都读到结尾）：它通到别的主机、那头断了的时候用。
pub fn serve(
    shared: &Arc<Shared>,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    hangup: impl Fn() + Send + Sync + 'static,
) {
    serve_peer(shared, reader, writer, hangup, None);
}

/// 同 [`serve`]，带着连上来的那个进程（[`Peer`]）。
pub fn serve_peer(
    shared: &Arc<Shared>,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    hangup: impl Fn() + Send + Sync + 'static,
    peer: Option<Peer>,
) {
    serve_from(shared, reader, writer, hangup, peer, Gate::Own);
}

/// 同 [`serve`]，浏览器经网关（[`crate::web`]）连上来的：只放行名单里的方法
/// （[`fr_core::web::method_allowed`]）。
pub fn serve_web(
    shared: &Arc<Shared>,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    hangup: impl Fn() + Send + Sync + 'static,
    browser: String,
) {
    serve_from(shared, reader, writer, hangup, None, Gate::Web(browser));
}

/// 同 [`serve`]，运行环境里的程序经它专用的套接字（[`crate::mcp::boxed`]）连上来的：只答凭条 `ticket` 的 MCP 服务
/// 和工具。
#[cfg(unix)]
pub fn serve_boxed(
    shared: &Arc<Shared>,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    hangup: impl Fn() + Send + Sync + 'static,
    ticket: String,
) {
    serve_from(shared, reader, writer, hangup, None, Gate::Boxed(ticket));
}

/// 从哪进来的：能调用哪些方法。
enum Gate {
    /// 这台电脑上、经 ssh 来的
    Own,
    /// 浏览器：哪一个
    Web(String),
    /// 运行环境里：凭条
    #[cfg_attr(not(unix), allow(dead_code))]
    Boxed(String),
}

impl Gate {
    /// 收不收；不收的回一句原因。
    fn refuses(&self, scope: u64, peek: Option<&Peek>) -> Option<&'static str> {
        let (allowed, why) = match self {
            Gate::Own => return None,
            Gate::Web(_) => (
                peek.is_some_and(|peek| {
                    fr_core::web::method_allowed(&peek.method)
                        && fr_core::web::params_allowed(&peek.method, &peek.params)
                }),
                tr("网页端无法执行此操作"),
            ),
            Gate::Boxed(ticket) => (
                peek.is_some_and(|peek| match peek.method.as_str() {
                    m::HELLO => peek.params["host"].as_str().unwrap_or_default().is_empty(),
                    m::PING | m::CANCEL => true,
                    fr_core::mcp::method::OPEN
                    | fr_core::mcp::method::SEND
                    | fr_core::memory::method::TOOL => peek.params["ticket"] == **ticket,
                    _ => false,
                }),
                tr("运行环境中无法执行此操作"),
            ),
        };
        (!allowed || scope != protocol::ROOT).then_some(why)
    }
}

/// 一条消息的头里只看这几样（网页来的先核对方法、参数，再决定收不收）。
#[derive(serde::Deserialize)]
struct Peek {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Value,
}

fn serve_from(
    shared: &Arc<Shared>,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    hangup: impl Fn() + Send + Sync + 'static,
    peer: Option<Peer>,
    gate: Gate,
) {
    let wire = Wire::new(writer);
    let root = Conn::join_peer(
        shared,
        wire.outbox(protocol::ROOT),
        None,
        Arc::new(hangup),
        peer.map(Arc::new),
    );
    if let Gate::Web(browser) = &gate {
        let _ = root.browser.set(browser.clone());
    }
    let mut root_watchers = Watchers::new();
    let mut scopes: HashMap<Scope, (Arc<Conn>, Watchers)> = HashMap::new();
    let mut input = BufReader::with_capacity(1 << 16, reader);
    let mut tunnel: Option<Arc<Tunnel>> = None;
    loop {
        let frame = match protocol::read_frame(&mut input) {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(err) => {
                // 只写哪里不对：消息里可能有密码、凭条
                crate::daemon::log(&format!(
                    "Could not read message from client {}: {}",
                    root.id,
                    err.root_cause()
                ));
                break;
            }
        };
        // 网页、运行环境来的：名单以外的方法不收。通到别的主机的也在这里把住（那头只当是这台 kuaid 来的）
        if !matches!(gate, Gate::Own) {
            let peek: Option<Peek> = serde_json::from_str(&frame.line).ok();
            let _lang = fr_core::i18n::scoped(*root.lang.locked());
            if let Some(why) = gate.refuses(frame.scope, peek.as_ref()) {
                if let Some(id) = peek.map(|peek| peek.id).filter(|id| *id != 0) {
                    let denied = Response {
                        id,
                        error: Some(ApiError::new(ErrorCode::Denied, why)),
                        ..Default::default()
                    };
                    wire.write_now(frame.scope, &denied);
                }
                continue;
            }
        }
        // 通到别的主机的连接：不解析，原样转过去（主机收得慢时在这里等，客户端跟着慢下来）。写不进去
        // 是那头断了：等它把原因告诉客户端、挂断这条连接（见 [`FrontSink`]），这里不抢着收尾
        if tunnel.is_none() {
            tunnel = root.tunnel();
        }
        if let Some(tunnel) = &tunnel {
            if frame.scope == protocol::ROOT {
                let _ = tunnel.send(&frame.line, &frame.payload);
            }
            continue;
        }
        let request: Request = match serde_json::from_str(&frame.line) {
            Ok(request) => request,
            Err(err) => {
                crate::daemon::log(&format!(
                    "Could not read message from client {}: {err}",
                    root.id
                ));
                break;
            }
        };
        let (scope, payload) = (frame.scope, frame.payload);
        let (conn, watchers) = match scopes.get_mut(&scope) {
            Some((conn, watchers)) => (&*conn, watchers),
            None if scope == protocol::ROOT => (&root, &mut root_watchers),
            // 没开、已经关了的：要回话的回一句，输入、取消这些丢掉
            None => {
                if request.id != 0 {
                    let _lang = fr_core::i18n::scoped(*root.lang.locked());
                    let closed = Response {
                        id: request.id,
                        error: Some(ApiError::new(ErrorCode::NotFound, tr("连接已关闭"))),
                        ..Default::default()
                    };
                    wire.write_now(scope, &closed);
                }
                continue;
            }
        };
        // 这个请求里写的错误、提示照这个客户端的语言（另起线程做的见 [`spawn`]）
        let _lang = fr_core::i18n::scoped(*conn.lang.locked());
        match (scope, request.method.as_str()) {
            (protocol::ROOT, m::SCOPE_OPEN) => {
                let opened = open_scope(shared, &root, &wire, &mut scopes, request.params);
                root.reply(request.id, opened);
            }
            (protocol::ROOT, m::SCOPE_CLOSE) => {
                let closed = (request.params.get("scope").and_then(Value::as_u64))
                    .and_then(|scope| scopes.remove(&scope));
                if let Some((conn, watchers)) = closed {
                    conn.leave(shared, watchers);
                }
                root.reply(request.id, Ok(json!({})));
            }
            (protocol::ROOT, m::SCOPE_ACK) => {
                let ask = |key: &str| request.params.get(key).and_then(Value::as_u64);
                if let (Some(scope), Some(bytes)) = (ask("scope"), ask("bytes"))
                    && let Some((conn, _)) = scopes.get(&scope)
                {
                    conn.out.acked(usize::try_from(bytes).unwrap_or(usize::MAX));
                }
            }
            _ => handle(shared, conn, request, payload, watchers),
        }
    }
    for (_, (conn, watchers)) in scopes {
        conn.leave(shared, watchers);
    }
    root.leave(shared, root_watchers);
}

/// 通到别的主机的连接这一头：主机发来的消息原样放进这个客户端的队列。
struct FrontSink {
    out: Outbox,
    hangup: Hangup,
    lang: Option<Lang>,
}

impl Sink for FrontSink {
    fn frame(&self, line: &str, payload: &[u8]) -> bool {
        self.out.forward(line, payload)
    }

    /// 那头断了：回一条 `id` 为 0 的错误（原因），等它发出去，再挂断这条连接。
    fn down(&self, down: Option<&Down>) {
        if let Some(down) = down {
            let _lang = fr_core::i18n::scoped(self.lang);
            let gone = Response {
                error: Some(ApiError::new(ErrorCode::Failed, down.message())),
                ..Default::default()
            };
            self.out.push(&gone, &[]);
            self.out.drain(Duration::from_secs(2));
        }
        (self.hangup)();
    }
}

#[cfg(test)]
mod prep_tests;

#[cfg(test)]
mod repo_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tunnel_tests;

#[cfg(test)]
mod write_loss_tests;
#[cfg(test)]
mod write_tests;
