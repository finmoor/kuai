//! 服务一个客户端：读它的请求，执行，把结果放进它的发送队列。
//!
//! 常驻时每个客户端（一条 ssh 连接经转接程序接进来）一个线程跑 [`serve`]；`--stdio` 时就一个。
//! 终端会话不属于哪个客户端，记在 [`Shared`] 里，客户端断开时只是从会话上断开。

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::events::{Subscribe, Topic};
use fr_core::exec::{self, Killer, OnStderr};
use fr_core::i18n::{Lang, tr};
use fr_core::protocol::{
    self, ARCHIVE_TERM, ApiError, Ask, DaemonInfo, DaemonStatus, ErrorCode, FilePut, FsWrite,
    GitResult, Hello, HelloAsk, LogAsk, LogLines, Request, Response, SshOpen, TermCapture,
    TermKeys, TermOpen, TermOpened, TermSend, method as m,
};
use fr_core::tf;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::VERSION;
use crate::archive::Archive;
use crate::events::Events;
use crate::files::{self, Uploads};
use crate::out::Outbox;
use crate::relay::Relays;
use crate::tasks::Tasks;
use crate::term::{Caller, Registry, Size};
use crate::workspaces::Workspaces;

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
    /// 对话会话
    pub agents: crate::agent::Agents,
    /// SSH 页开着的端口转发
    pub forwards: crate::sshx::forward::Forwards,
    /// 订阅（`events.subscribe`）
    pub events: Arc<Events>,
    /// 最近一次有客户端连着的时间：闲了多久从它算
    last_busy: Mutex<Instant>,
    /// 这个程序什么时候开始运行的
    started: Instant,
}

impl Shared {
    pub fn new(terms: Registry, control: Option<Box<dyn Control>>, build: String) -> Arc<Shared> {
        // 单元测试不往用户的目录里归档
        let archive = match cfg!(test) {
            true => Archive::off(),
            false => Archive::new(Archive::default_dir()),
        };
        // 常驻进程启动时：上一个程序没来得及删的 SSH 日志清掉（接过来的会话的留着）
        if control.is_some() && !cfg!(test) {
            crate::sshx::sweep(&crate::sshx::run_dir(), &terms.ssh_logs());
        }
        // 设了代理的，git 从一开始就带上
        if !cfg!(test) {
            crate::proxy::init(Workspaces::default_file().path().to_path_buf());
        }
        Self::build(
            terms,
            control,
            build,
            files::default_dir(),
            Workspaces::default_file(),
            archive,
        )
    }

    /// 同 [`Self::new`]，传上来的文件放到 `drop_dir`、仓库列表和工作区存在 `workspaces` 指定的地方（测试用）。
    #[cfg(test)]
    pub fn with_dirs(
        terms: Registry,
        control: Option<Box<dyn Control>>,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
    ) -> Arc<Shared> {
        let archive = Archive::new(workspaces.path().with_file_name("archive"));
        Self::build(terms, control, build, drop_dir, workspaces, archive)
    }

    fn build(
        terms: Registry,
        control: Option<Box<dyn Control>>,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
        archive: Archive,
    ) -> Arc<Shared> {
        let tasks = Tasks::new(workspaces.path().with_file_name("tasks.json"));
        // 单元测试不往用户的目录里存
        let agents = crate::agent::Agents::new(match cfg!(test) {
            true => None,
            false => Some(workspaces.path().with_file_name("agents")),
        });
        let listed = agents.clone();
        terms.set_extra(Box::new(move || listed.list()));
        let events = Arc::new(Events::default());
        workspaces.attach(events.clone());
        tasks.attach(events.clone());
        archive.attach(events.clone());
        let shared = Arc::new(Shared {
            terms,
            conns: Mutex::default(),
            next_conn: AtomicU64::new(1),
            control,
            build,
            drop_dir,
            workspaces,
            tasks,
            archive,
            agents,
            forwards: Default::default(),
            events,
            last_busy: Mutex::new(Instant::now()),
            started: Instant::now(),
        });
        // 程序结束时归档
        let weak = Arc::downgrade(&shared);
        shared.terms.on_end(Box::new(move |session, _| {
            weak.upgrade()
                .is_some_and(|shared| Archive::ended(&shared, session))
        }));
        // 会话的名字：记在哪（单元测试不往用户的目录里存），起名字用到的会话以外的
        if !cfg!(test) {
            let file = shared.workspaces.path().with_file_name("names.json");
            shared.terms.names().load(file);
        }
        let weak = Arc::downgrade(&shared);
        shared.terms.set_context(Box::new(move || {
            weak.upgrade()
                .map(|shared| shared.name_context())
                .unwrap_or_default()
        }));
        shared
    }

    /// 起名字用到的会话以外的：主机的预设、在跑的定时任务、主机现在的本地时间。
    fn name_context(&self) -> crate::names::Context {
        let presets = (self.workspaces.get().presets).unwrap_or_else(fr_core::preset::builtins);
        let file = self.tasks.get();
        let runs = (file.runs.iter())
            .filter(|run| run.ended.is_none())
            .filter_map(|run| {
                let task = file.task(&run.task)?;
                Some(crate::names::RunOf {
                    term: run.term.clone()?,
                    task: task.id.clone(),
                    name: task.name.clone(),
                    run: run.id.clone(),
                    at: run.at,
                    started: run.started,
                })
            })
            .collect();
        crate::names::Context {
            presets,
            runs,
            now: Some(crate::clock::now().wall),
        }
    }

    /// 常驻进程启动后：补存上次意外退出时在跑的会话，开始记在跑的。
    pub fn start_archive(self: &Arc<Self>) {
        let adopted: Vec<(String, u64)> = self
            .terms
            .all()
            .iter()
            .map(|session| (session.id.clone(), session.created_at()))
            .collect();
        self.archive.recover(&adopted);
        Archive::start(self);
    }

    pub fn clients(&self) -> usize {
        self.conns.lock().unwrap().len()
    }

    /// 没有客户端连着、也没有终端会话，已经这样多久了。还有的话是 0。
    pub fn idle_for(&self) -> Duration {
        let mut last_busy = self.last_busy.lock().unwrap();
        // 有按时运行的任务、干着活的对话会话、开着的端口转发也不算闲着：退出了就没人按时运行、
        // 干活和转发也断了
        if self.clients() > 0
            || self.terms.count() > 0
            || self.tasks.has_scheduled()
            || self.agents.busy()
            || self.forwards.busy()
        {
            *last_busy = Instant::now();
            return Duration::ZERO;
        }
        last_busy.elapsed()
    }

    /// 杀掉所有客户端正在跑的 git（升级换程序前）。
    pub fn kill_git(&self) {
        for conn in self.conns.lock().unwrap().values() {
            conn.kill_git();
        }
    }

    pub fn info(&self) -> DaemonInfo {
        DaemonInfo {
            api: protocol::API,
            version: VERSION.into(),
            build: self.build.clone(),
            pid: std::process::id(),
            terms: self.terms.count(),
            clients: self.clients(),
            #[cfg(windows)]
            session: Some(crate::win::session_id()),
            #[cfg(not(windows))]
            session: None,
            #[cfg(windows)]
            guarded: crate::win::redirect_guarded(),
            #[cfg(not(windows))]
            guarded: false,
        }
    }

    /// `daemon.status`：常驻进程的情况、开机时启动开没开、几个定时任务。
    pub fn status(&self) -> DaemonStatus {
        let (autostart, autostart_error) = match crate::autostart::enabled() {
            Ok(on) => (Some(on), String::new()),
            Err(err) => (None, format!("{err:#}")),
        };
        let (tasks, task_terms) = self.tasks.counts();
        DaemonStatus {
            info: self.info(),
            uptime: self.started.elapsed().as_secs(),
            clock: crate::clock::now().clock,
            autostart,
            autostart_error,
            tasks,
            task_terms,
            proxy: crate::proxy::state(),
        }
    }

    /// SSH 主机的密码、口令存在哪（状态文件旁边，见 [`crate::sshx::secrets`]）。
    pub fn ssh_secrets(&self) -> PathBuf {
        crate::sshx::secrets::path(self.workspaces.path())
    }

    /// 照存着的把端口转发对一遍（见 [`crate::sshx::forward::Forwards::sync`]）。`asker`：新起的要
    /// 密码时问哪个客户端、它带来的密码；没有就不问人（常驻进程启动时、改了设置）。
    pub fn sync_forwards(&self, asker: Option<(&Conn, BTreeMap<String, String>)>) {
        let Ok(helper) = crate::exe() else {
            return;
        };
        let mut secrets = crate::sshx::secrets::load(&self.ssh_secrets());
        let (conn, env, quiet) = match asker {
            Some((conn, carried)) => {
                secrets.extend(carried);
                (conn.id, conn.env(), false)
            }
            None => (0, Vec::new(), true),
        };
        let dial = crate::sshx::sftp::Dial {
            store: self.workspaces.get(),
            secrets,
            conn,
            env,
            helper,
            run: self.ssh_run_dir(),
        };
        self.forwards.sync(dial, quiet);
    }

    /// SSH 会话的日志放在哪：运行目录；单元测试放在状态文件旁边，不碰用户的目录。
    pub(crate) fn ssh_run_dir(&self) -> PathBuf {
        match cfg!(test) {
            true => self.workspaces.path().with_file_name("run"),
            false => crate::sshx::run_dir(),
        }
    }

    /// 服务器上的 git、ssh 要密码时转给客户端：把自己设成 askpass 程序，助手进程连回来时带着
    /// 是哪个客户端的 git 在问（[`Conn::env`] 里的标记），就去问那个客户端。
    /// `dir` 是放套接字文件的目录。
    pub fn start_askpass(self: &Arc<Self>, dir: &Path) {
        let Ok(exe) = crate::exe() else {
            return;
        };
        let shared = Arc::downgrade(self);
        let started = fr_core::askpass::serve_tagged_in(dir, &exe, move |prompt, tag| {
            let shared = shared.upgrade()?;
            let tag = tag?;
            // SSH 会话、转接的 ssh：存着的密码、口令先答一次，别的问发起的客户端
            let id: u64 = match crate::sshx::answers::reply(tag, prompt) {
                Some(crate::sshx::answers::Reply::Saved(secret)) => return Some(secret),
                Some(crate::sshx::answers::Reply::Refuse) => return None,
                Some(crate::sshx::answers::Reply::Ask(conn)) => conn,
                None => tag.strip_prefix('c')?.parse().ok()?,
            };
            let conn = shared.conns.lock().unwrap().get(&id).cloned()?;
            let answer = conn.ask(prompt)?;
            crate::sshx::answers::answered(tag, prompt, &answer);
            Some(answer)
        });
        match started {
            Ok(env) => fr_core::git::set_extra_env(env),
            // 开不了也照常工作，只是要密码的操作会直接失败
            Err(err) => crate::daemon::log(&format!("密码转发不可用：{err:#}")),
        }
    }
}

/// 一个连着的客户端。
pub struct Conn {
    id: u64,
    out: Outbox,
    /// 还在跑的请求（git、ssh、跟着日志），按请求编号记，取消时停下
    running: Mutex<HashMap<u64, Stop>>,
    /// 发给客户端、还没得到回答的密码请求，按询问的编号记
    asks: Mutex<HashMap<u64, mpsc::Sender<Option<String>>>>,
    next_ask: AtomicU64,
    /// 这条 ssh 连接转发过来的 ssh-agent 套接字
    auth_sock: Mutex<Option<String>>,
    /// 正在传上来的文件；连接断开时没传完的跟着删掉
    uploads: Mutex<Uploads>,
    /// 替它连这台电脑配置的服务器的 ssh，断开时跟着结束
    relays: Arc<Relays>,
    /// 客户端握手（`hello`）时说的语言：回给它的错误、提示照这个写；没说的用 kuaid 自己的
    lang: Mutex<Option<Lang>>,
    /// 同一个文件的 `fs.pwrite` 排着队做（见 [`Writes`]）
    writes: Arc<Writes>,
    /// SSH 页「文件」用的 SFTP 连接，断开时跟着结束
    sftp: Arc<crate::sshx::sftp::Pool>,
}

/// 取消（`cancel`、客户端断开）时怎么停下一个在跑的请求。
#[derive(Clone)]
enum Stop {
    /// 它启动的进程：杀掉
    Kill(Killer),
    /// 自己的线程：看到标记就退出
    Flag(Arc<AtomicBool>),
}

impl Stop {
    fn stop(&self) {
        match self {
            Stop::Kill(killer) => killer.kill(),
            Stop::Flag(flag) => flag.store(true, Ordering::Relaxed),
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
        let mut queues = self.0.lock().unwrap();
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
                let mut queues = writes.0.lock().unwrap();
                next = queues.get_mut(&key).and_then(|queue| queue.pop_front());
                if next.is_none() {
                    queues.remove(&key);
                }
            }
        });
    }
}

/// 在新线程里做：慢的请求不堵着这条连接上的后续请求。线程里写的错误、提示照发请求的客户端的语言。
fn spawn(job: impl FnOnce() + Send + 'static) {
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        job();
    });
}

/// 参数读不出来。
fn bad(err: serde_json::Error) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)).into()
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
        root: running_as_root(),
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

    /// 这个客户端的 git 进程多带的环境变量：标出是谁的（要密码时知道去问谁），
    /// 带上它那条 ssh 连接转发过来的 ssh-agent。
    fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![(
            fr_core::askpass::TAG_ENV.to_string(),
            format!("c{}", self.id),
        )];
        if let Some(sock) = self.auth_sock.lock().unwrap().clone() {
            env.push(("SSH_AUTH_SOCK".into(), sock));
        }
        env
    }

    /// 问这个客户端要密码，等它回答。
    fn ask(&self, prompt: &str) -> Option<String> {
        let id = self.next_ask.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.asks.lock().unwrap().insert(id, tx);
        let ask = Response {
            ask: Some(Ask::new(id, 0, prompt)),
            ..Default::default()
        };
        self.out.push(&ask, &[]);
        // 客户端断开时登记的那一头被丢掉，这里马上返回
        let answer = rx.recv_timeout(ASK_TIMEOUT).ok().flatten();
        self.asks.lock().unwrap().remove(&id);
        answer
    }

    /// 杀掉它正在跑的 git，结束替它连服务器的 ssh。
    fn kill_git(&self) {
        for running in self.running.lock().unwrap().values() {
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
}

/// 服务一个客户端，直到它断开（`reader` 读到头）。
pub fn serve(shared: &Arc<Shared>, reader: impl Read, writer: impl Write + Send + 'static) {
    let conn = Arc::new(Conn {
        id: shared.next_conn.fetch_add(1, Ordering::Relaxed),
        out: Outbox::new(writer),
        running: Mutex::default(),
        asks: Mutex::default(),
        next_ask: AtomicU64::new(1),
        auth_sock: Mutex::default(),
        uploads: Mutex::new(Uploads::new(shared.drop_dir.clone())),
        relays: Arc::default(),
        lang: Mutex::default(),
        writes: Arc::default(),
        sftp: Arc::default(),
    });
    shared.conns.lock().unwrap().insert(conn.id, conn.clone());
    let mut watchers: HashMap<u64, fr_core::watch::Watcher> = HashMap::new();
    let mut input = BufReader::with_capacity(1 << 16, reader);
    loop {
        match protocol::read_message::<_, Request>(&mut input) {
            Ok(Some((request, payload))) => {
                // 这个请求里写的错误、提示照这个客户端的语言（另起线程做的见 [`spawn`]）
                let _lang = fr_core::i18n::scoped(*conn.lang.lock().unwrap());
                handle(shared, &conn, request, payload, &mut watchers);
            }
            Ok(None) => break,
            Err(err) => {
                crate::daemon::log(&format!("客户端 {} 发来的消息读不了：{err:#}", conn.id));
                break;
            }
        }
    }
    // 客户端断开了：它的 git 杀掉、监听停掉、等着的密码请求当作取消；终端会话留着
    conn.kill_git();
    conn.sftp.close();
    crate::sshx::answers::drop_conn(conn.id);
    // 它转发过 ssh-agent：固定地址可能正指着它，改指到别的还连着、也转发了的连接上
    if conn.auth_sock.lock().unwrap().is_some()
        && let Some(control) = &shared.control
    {
        let other = shared
            .conns
            .lock()
            .unwrap()
            .values()
            .filter(|other| other.id != conn.id)
            .find_map(|other| other.auth_sock.lock().unwrap().clone());
        if let Some(sock) = other {
            control.auth_sock(&sock);
        }
    }
    drop(watchers);
    shared.events.leave(conn.id, None);
    shared.terms.detach(conn.id, None);
    shared.agents.unwatch(conn.id, None);
    conn.asks.lock().unwrap().clear();
    shared.conns.lock().unwrap().remove(&conn.id);
    *shared.last_busy.lock().unwrap() = Instant::now();
    conn.out.close();
}

/// `events.subscribe`：各主题推快照（或者补发 `since` 以后的改动），之后推改动，直到取消或断开。
fn subscribe(shared: &Shared, conn: &Conn, id: u64, params: Value) -> Result<()> {
    let mut ask: Subscribe = serde_json::from_value(params).map_err(bad)?;
    ask.topics.sort();
    ask.topics.dedup();
    if ask.topics.is_empty() {
        bail!(bad_param("topics"));
    }
    let (events, out) = (&shared.events, &conn.out);
    for topic in ask.topics {
        let since = ask.since.get(&topic).copied();
        match topic {
            Topic::State => shared.workspaces.join(events, conn.id, id, out, since),
            Topic::Tasks => shared.tasks.join(events, conn.id, id, out, since),
            Topic::Archives => shared.archive.join(events, conn.id, id, out, since),
            Topic::Sessions => shared.terms.join(events, conn.id, id, out, since),
        }
    }
    Ok(())
}

/// `session.archive`：存下再结束。对话会话没说过话、没什么可存的回 `{}`。没给名字用会话起的名字。
fn archive_session(shared: &Shared, id: &str, name: &str) -> Result<Value> {
    let given = match name.trim().is_empty() {
        true => (shared.terms.sessions().into_iter())
            .find(|info| info.term == id)
            .map(|info| info.name)
            .unwrap_or_default(),
        false => name.to_string(),
    };
    let name = given.as_str();
    if fr_core::agent::is_agent_id(id) {
        return match shared.agents.close(id, true) {
            Some(info) => Ok(serde_json::to_value(
                shared.archive.save_agent(info, name)?,
            )?),
            None => Ok(json!({})),
        };
    }
    Ok(serde_json::to_value(archive_term(shared, id, name)?)?)
}

/// 存下终端的画面再结束它。定时任务的终端不归档。
fn archive_term(shared: &Shared, term: &str, name: &str) -> Result<fr_core::protocol::Archived> {
    let session = shared
        .terms
        .get(term)
        .ok_or_else(|| gone(tr("终端已结束")))?;
    if shared.tasks.owns(&session) {
        bail!(ApiError::new(
            ErrorCode::Conflict,
            tr("此终端由定时任务运行。请在「定时任务」页结束。")
        ));
    }
    let saved = shared
        .archive
        .save(
            &session,
            fr_core::protocol::ArchiveReason::Manual,
            name,
            true,
        )?
        .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, tr("当前主机未开启归档")))?;
    session.discard();
    shared.terms.close(term);
    Ok(saved)
}

fn handle(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: Vec<u8>,
    watchers: &mut HashMap<u64, fr_core::watch::Watcher>,
) {
    let id = request.id;
    let param = |name: &str| request.params.get(name);
    let text = |name: &str| {
        param(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match request.method.as_str() {
        m::GIT_EXEC => start_git(conn, request, payload),
        "cancel" => {
            if let Some(target) = param("id").and_then(Value::as_u64) {
                // 不会卡住读下一个请求：Windows 上要启动 taskkill，kill 放在别的线程里做
                if let Some(running) = conn.running.lock().unwrap().get(&target).cloned() {
                    running.stop();
                }
                watchers.remove(&target);
                shared.events.leave(conn.id, Some(target));
                shared.terms.detach(conn.id, Some(target));
                shared.agents.unwatch(conn.id, Some(target));
                conn.relays.kill(target);
                conn.sftp.cancel(target);
            }
        }
        m::EVENTS_SUBSCRIBE => {
            if let Err(err) = subscribe(shared, conn, id, request.params) {
                conn.reply(id, Err(err));
            }
        }
        // 归档
        "archive.delete" => {
            let deleted = required(&request.params, "id")
                .and_then(|archive| shared.archive.delete(&archive))
                .map(|info| {
                    if info.agent.is_some() {
                        shared.agents.delete_archived(&info.term);
                    }
                    json!({})
                });
            conn.reply(id, deleted);
        }
        "archive.rename" => {
            let name = text("name");
            let renamed = required(&request.params, "id")
                .and_then(|archive| shared.archive.rename(&archive, &name));
            conn.reply(id, renamed.map(|()| json!({})));
        }
        "archive.view" => {
            match required(&request.params, "id")
                .and_then(|archive| shared.archive.screen(&archive))
            {
                Ok((info, dump)) => {
                    let opened = TermOpened {
                        term: format!("{ARCHIVE_TERM}{}", info.id),
                        created: false,
                        restore: vec![dump.len() as u64],
                    };
                    let header = Response {
                        id,
                        chunk: true,
                        result: Some(json!(opened)),
                        ..Default::default()
                    };
                    conn.out.push(&header, &[]);
                    crate::term::push_dump(&conn.out, id, &dump);
                    conn.out
                        .push(&crate::term::exit_message(id, info.exit, None), &[]);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        // 存画面、认会话号要读文件，放到自己的线程里
        m::SESSION_ARCHIVE => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(session) => {
                let name = text("name");
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || conn.reply(id, archive_session(&shared, &session, &name)));
            }
        },
        "relay.open" => {
            let opened = serde_json::from_value::<RelayOpen>(request.params)
                .map_err(bad)
                .and_then(|params| {
                    let helper = own_exe()?;
                    let store = shared.workspaces.get();
                    let cmd = crate::relay::command(
                        &store,
                        (&params.server, &params.command),
                        &conn.env(),
                        &helper,
                        params.quiet,
                    )?;
                    conn.relays.open(id, cmd, &conn.out)
                });
            if let Err(err) = opened {
                conn.reply(id, Err(err));
            }
        }
        "relay.input" => {
            if let Some(relay) = param("relay").and_then(Value::as_u64) {
                let eof = param("eof").and_then(Value::as_bool) == Some(true);
                conn.relays.input(relay, payload, eof);
            }
        }
        "task.apply" => {
            let applied = serde_json::from_value::<TaskApply>(request.params)
                .map_err(bad)
                .and_then(|params| shared.tasks.apply(&params.ops))
                .and_then(|file| Ok(serde_json::to_value(file)?));
            conn.reply(id, applied);
        }
        // 立即运行：开终端可能要等一会儿（Windows 上要等托管进程起来），放到自己的线程里
        "task.run" => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(task) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || {
                    let run = shared.tasks.run_now(&shared, &task);
                    conn.reply(id, run.and_then(|run| Ok(serde_json::to_value(run)?)));
                });
            }
        },
        // 读模型列表要运行程序（OpenCode、Antigravity CLI 要好几秒），放到自己的线程里
        "models.list" => {
            let asked =
                serde_json::from_value::<fr_core::tasks::ModelAsk>(request.params).map_err(bad);
            let conn = conn.clone();
            spawn(move || {
                let list = asked.and_then(|ask| crate::models::list(&ask));
                conn.reply(id, list.and_then(|list| Ok(serde_json::to_value(list)?)));
            });
        }
        // 查、写信任：Linux 上头一次要问登录 shell 的环境变量，也放到自己的线程里
        m::TRUST_GET | m::TRUST_GRANT => {
            let grant = request.method == m::TRUST_GRANT;
            let asked = serde_json::from_value::<fr_core::tasks::TrustAsk>(request.params)
                .map_err(bad)
                .map(|ask| fr_core::tasks::TrustAsk { grant, ..ask });
            let conn = conn.clone();
            spawn(move || {
                let state = asked.and_then(|ask| crate::tasks::trust(&ask));
                conn.reply(id, state.and_then(|state| Ok(serde_json::to_value(state)?)));
            });
        }
        // 给不绑仓库的会话建目录、替程序信任它：和 `task_trust` 一样放到自己的线程里
        "session.dir" => {
            let asked = serde_json::from_value::<fr_core::tasks::SessionDirAsk>(request.params)
                .map_err(bad);
            let conn = conn.clone();
            spawn(move || {
                let made = asked.and_then(|ask| crate::tasks::session_dir(&ask));
                conn.reply(id, made.and_then(|made| Ok(serde_json::to_value(made)?)));
            });
        }
        // 定时任务运行出来的：先存下最后的画面再结束，收拾工作树。要在任务锁里跑 git，
        // 放到自己的线程里，不堵着这条连接上的后续请求
        m::SESSION_CLOSE => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(term) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || {
                    if fr_core::agent::is_agent_id(&term) {
                        let closed = shared.agents.get(&term).is_some();
                        shared.agents.close(&term, false);
                        conn.reply(id, Ok(json!({ "closed": closed })));
                        return;
                    }
                    let closed =
                        shared.tasks.close_term(&shared, &term) || shared.terms.close(&term);
                    shared.archive.forget_live(&term);
                    conn.reply(id, Ok(json!({ "closed": closed })));
                });
            }
        },
        // 不再等代理：终端里的命令不输入；对话会话不启动程序，排着的话还给客户端（放回输入框）
        m::SESSION_CANCEL_LAUNCH => {
            let cancelled = required(&request.params, "id").and_then(|session| {
                if fr_core::agent::is_agent_id(&session) {
                    let texts = shared.agents.cancel_wait(&session)?;
                    return Ok(json!({ "texts": texts }));
                }
                let term = shared
                    .terms
                    .get(&session)
                    .ok_or_else(|| gone(tr("终端已结束")))?;
                if !term.cancel_launch() {
                    bail!(ApiError::new(ErrorCode::Conflict, tr("未在等待代理")));
                }
                // 命令不输入了：不再算从预设开的（列表里不叫预设的名字，重启也不再输入）
                shared.terms.set(&session, None, Some(None))?;
                Ok(json!({}))
            });
            conn.reply(id, cancelled);
        }
        m::TASK_CANCEL => {
            let cancelled = required(&request.params, "run")
                .and_then(|run| shared.tasks.cancel(&run))
                .map(|()| json!({}));
            conn.reply(id, cancelled);
        }
        "task.screen" => {
            match required(&request.params, "run").and_then(|run| shared.tasks.screen(&run)) {
                Ok(bytes) => {
                    let response = Response {
                        id,
                        result: Some(json!({})),
                        bytes: bytes.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&response, &bytes);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        m::SESSION_LIST => {
            let items = shared.terms.sessions();
            conn.reply(id, Ok(json!({ "items": items })));
        }
        m::SESSION_SET => {
            let set = (|| {
                let wanted = required(&request.params, "id")?;
                let name = match param("name") {
                    None => None,
                    Some(value) => Some(value.as_str().ok_or_else(|| bad_param("name"))?),
                };
                // null 是去掉
                let start = match param("start") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(value) => Some(Some(serde_json::from_value(value.clone()).map_err(bad)?)),
                };
                shared.terms.set(&wanted, name, start)
            })();
            conn.reply(id, set.map(|()| json!({})));
        }
        m::SESSION_GET => {
            let found = required(&request.params, "id")
                .and_then(|wanted| {
                    shared
                        .terms
                        .sessions()
                        .into_iter()
                        .find(|info| info.term == wanted)
                        .ok_or_else(|| gone(tr("会话已结束")))
                })
                .and_then(|info| Ok(serde_json::to_value(info)?));
            conn.reply(id, found);
        }
        "ssh.open" => {
            let opened = serde_json::from_value::<SshOpen>(request.params)
                .map_err(bad)
                .and_then(|params| open_ssh(shared, conn, id, &params));
            if let Err(err) = opened {
                conn.reply(id, Err(err));
            }
        }
        method if method.starts_with("chat.") || method == m::QUOTA_GET => {
            let method = method.to_string();
            agent_request(shared, conn, request, &method);
        }
        // 可能要等登录、等网络：各在各的线程里做，这边接着读下一个请求（其中可能就有密码的回答）
        method if method.starts_with("sftp.") => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                let result = sftp_request(&shared, &conn, request, &payload);
                conn.sftp.end(id);
                match result {
                    Ok((result, bytes)) => {
                        let response = Response {
                            id,
                            result: Some(result),
                            bytes: bytes.len() as u64,
                            ..Default::default()
                        };
                        conn.send(&response, &bytes);
                    }
                    Err(err) => conn.reply(id, Err(err)),
                }
            });
        }
        // 要起 ssh-keygen、可能要等登录：同上
        method if method.starts_with("ssh.key.") => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_key_request(&shared, &conn, request, &payload));
            });
        }
        // 一直开着，隔几秒回一份：同上
        "ssh.load" => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_load_request(&shared, &conn, request));
            });
        }
        // 要等登录：同上
        m::SSH_FORWARD_START | m::SSH_FORWARD_STOP | m::SSH_FORWARD_OPEN => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_forward_request(&shared, &conn, request));
            });
        }
        "state.apply" => {
            let applied = serde_json::from_value::<StateApply>(request.params)
                .map_err(bad)
                .and_then(|params| {
                    use fr_core::store::Op;
                    let store = shared.workspaces.apply_at(&params.ops, params.rev)?;
                    // 主机删了，存着的密码不留
                    let removed = |op: &Op| matches!(op, Op::RemoveHost { .. });
                    if params.ops.iter().any(removed) {
                        crate::sshx::secrets::prune(&shared.ssh_secrets(), |id| {
                            store.host(id).is_some()
                        });
                    }
                    // 转发、它经过的主机改了：开着的照新的重起，删了的停
                    let rerouted = |op: &Op| {
                        matches!(
                            op,
                            Op::PutForward { .. }
                                | Op::RemoveForward { .. }
                                | Op::PutHost { .. }
                                | Op::RemoveHost { .. }
                                | Op::PutGroup { .. }
                                | Op::RemoveGroup { .. }
                                | Op::SetServers { .. }
                        )
                    };
                    if params.ops.iter().any(rerouted) {
                        shared.sync_forwards(None);
                    }
                    // 代理改了：git 马上换，新开的会话用新的
                    if params.ops.iter().any(|op| {
                        matches!(op, Op::SetProxy { .. } | Op::SetOpencodeStandalone { .. })
                    }) {
                        crate::proxy::refresh();
                    }
                    Ok(serde_json::to_value(store)?)
                });
            conn.reply(id, applied);
        }
        m::REPO_WATCH => {
            // 自己结束了的（仓库目录没了、换了）不再留着
            watchers.retain(|_, watcher| watcher.is_running());
            let repo = param("repo").and_then(Value::as_str).unwrap_or_default();
            let (out, end) = (conn.out.clone(), conn.out.clone());
            let started = fr_core::watch::watch(
                Path::new(repo),
                move || {
                    let changed = Response {
                        id,
                        chunk: true,
                        ..Default::default()
                    };
                    // 「有变化」都一样：还没发出去的有一条就够了
                    out.push_latest(id, &changed, &[]);
                },
                // 告诉客户端监听结束了：它过一会儿重新装，装在原处新建的那个目录上
                move |reason| {
                    let ended = Response {
                        id,
                        error: Some(ApiError::new(ErrorCode::Failed, reason)),
                        ..Default::default()
                    };
                    end.push(&ended, &[]);
                },
            );
            match started {
                Ok(watcher) => {
                    watchers.insert(id, watcher);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        "answer" => {
            let waiter = param("id")
                .and_then(Value::as_u64)
                .and_then(|ask| conn.asks.lock().unwrap().remove(&ask));
            if let Some(waiter) = waiter {
                let answer = param("answer").and_then(Value::as_str).map(str::to_string);
                let _ = waiter.send(answer);
            }
        }
        m::BRIDGE_AGENT | legacy::BRIDGE => {
            let reported = param("auth_sock")
                .and_then(Value::as_str)
                .map(str::to_string);
            // 固定地址马上改指到这条连接转发来的：按编号接回的旧终端（term_attach 不经 term_env）
            // 里的 shell 用的也是固定地址，原来要等下次新开终端才改指，期间指着断掉的连接
            if let (Some(control), Some(sock)) = (&shared.control, &reported) {
                control.auth_sock(sock);
            }
            *conn.auth_sock.lock().unwrap() = reported;
        }
        "term.open" => {
            let opened = serde_json::from_value::<TermOpen>(request.params)
                .map_err(bad)
                .and_then(|params| {
                    let mut env = term_env(shared, conn);
                    if let Some(first) = &params.launch {
                        env.push((fr_core::task::PROMPT_ENV.to_string(), first.prompt.clone()));
                    }
                    let created = shared
                        .terms
                        .open(&params, env, conn.caller(id), &conn.out)?;
                    // 新开的、带着要输入的命令（新建会话页）：等提示符出来替用户输入
                    if let (Some(session), Some(first)) = (created, params.launch) {
                        let name = params
                            .start
                            .as_ref()
                            .map_or("", |start| start.name.as_str());
                        crate::tasks::type_first(session, first, name, &params.shell);
                    }
                    Ok(())
                });
            if let Err(err) = opened {
                conn.reply(id, Err(err));
            }
        }
        "term.attach" => {
            let attached = term_params(&request).and_then(|params| {
                let size = Size::new(params.cols, params.rows);
                shared
                    .terms
                    .attach(&params.term, size, params.watch, conn.caller(id), &conn.out)
            });
            if let Err(err) = attached {
                conn.reply(id, Err(err));
            }
        }
        "term.input" => {
            let term = param("term").and_then(Value::as_str).unwrap_or_default();
            if let Some(session) = shared.terms.get(term) {
                session.typed(payload);
            }
        }
        m::TERM_CAPTURE | m::TERM_SEND | m::TERM_KEYS => {
            // `term.send` 回车前要等一会儿：放到自己的线程里，等完再回
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, term_request(&shared, request)));
        }
        m::DAEMON_LOG => daemon_log(conn, id, request.params),
        "term.resize" => {
            if let Ok(params) = term_params(&request)
                && let Some(session) = shared.terms.get(&params.term)
            {
                session.resize(Size::new(params.cols, params.rows));
            }
        }
        "fs.upload" => {
            let reply = serde_json::from_value::<FilePut>(request.params)
                .map_err(bad)
                .and_then(|params| conn.uploads.lock().unwrap().put(params, &payload))
                .and_then(|mut reply| {
                    reply.path = reply.path.map(|path| crate::dirs::shown(&path));
                    Ok(serde_json::to_value(reply)?)
                });
            conn.reply(id, reply);
        }
        method if method.starts_with("fs.") || method == m::REPO_SUBREPOS => {
            // 读写文件可能慢（大文件、网络盘）：放到自己的线程里，这边接着读下一个请求。同一个文件的
            // 写入排着队做（见 `Writes`）
            let queue = (method == "fs.pwrite").then(|| {
                let text = |name: &str| param(name).and_then(Value::as_str).unwrap_or_default();
                format!("{}\n{}", text("repo"), text("path"))
            });
            let writes = conn.writes.clone();
            let conn = conn.clone();
            let lang = fr_core::i18n::lang();
            let job = move || match {
                let _lang = fr_core::i18n::scoped(Some(lang));
                fs_request(request, &payload)
            } {
                Ok((result, bytes)) => {
                    let response = Response {
                        id,
                        result: Some(result),
                        bytes: bytes.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&response, &bytes);
                }
                Err(err) => conn.reply(id, Err(err)),
            };
            match queue {
                Some(key) => writes.push(key, Box::new(job)),
                None => spawn(job),
            }
        }
        m::DAEMON_UPGRADE => {
            let failed = match (&shared.control, required(&request.params, "exe")) {
                (Some(control), Ok(exe)) => control.upgrade(shared, &exe),
                (Some(_), Err(err)) => err,
                (None, _) => not_resident(),
            };
            conn.reply(id, Err(failed));
        }
        // 用自己这一版重新起一遍（Windows 上从会话 0 搬到桌面上用）。办成了不回答，连接直接断
        m::DAEMON_MOVE => {
            let failed = match (&shared.control, own_exe()) {
                (Some(control), Ok(exe)) => control.upgrade(shared, &exe.to_string_lossy()),
                (Some(_), Err(err)) => err,
                (None, _) => not_resident(),
            };
            conn.reply(id, Err(failed));
        }
        m::DAEMON_SHUTDOWN => match &shared.control {
            Some(control) => {
                conn.reply(id, Ok(json!({})));
                conn.out.drain(Duration::from_secs(2));
                control.shutdown(shared);
            }
            None => conn.reply(id, Err(not_resident())),
        },
        m::HELLO => {
            let ask: HelloAsk = serde_json::from_value(request.params).unwrap_or_default();
            if ask.protocol.is_some() {
                legacy::hello(conn, id);
                return;
            }
            let lang = Lang::parse(&ask.lang);
            *conn.lang.lock().unwrap() = lang;
            // 握手时说的语言马上就用：版本对不上的错误也照它的语言写
            let _lang = fr_core::i18n::scoped(lang);
            conn.reply(id, hello(shared, &ask));
        }
        legacy::INFO => legacy::info(shared, conn, id),
        // 带着代理的状态：要连一下代理（连不上的等到超时），不卡住这条连接
        m::DAEMON_STATUS | m::AUTOSTART_SET => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, simple(&shared, &request)));
        }
        _ => conn.reply(id, simple(shared, &request)),
    }
}

/// 过渡（只留 2.0 一版）：1.x 的 Kuai 连上已经换成 2.0 的常驻进程（另一台电脑上的 Kuai 先更新了）。
/// 它的转接程序先问 `info`、再报 `bridge`，Kuai 握手带 `protocol`；`error` 当一句话读，读不了 v1 的
/// 对象，原来转接程序一直重问 `info` 到超时。回它读得懂的，Kuai 上显示「请更新 Kuai」。Windows 上
/// 1.x 连的是回环端口，到不了这里。
mod legacy {
    use super::*;

    pub const INFO: &str = "info";
    pub const BRIDGE: &str = "bridge";

    /// `daemon.info` 加上 1.x 必有的 `protocol`。版本比它新，它不会来换。
    pub fn info(shared: &Shared, conn: &Conn, id: u64) {
        let mut info = serde_json::to_value(shared.info()).unwrap_or_default();
        if let Some(info) = info.as_object_mut() {
            info.insert("protocol".into(), json!(0));
        }
        conn.out.push_raw(&json!({ "id": id, "result": info }));
    }

    pub fn hello(conn: &Conn, id: u64) {
        let message = tf!(
            "主机 kuaid {version}。请将 Kuai 更新至 2.0 或更高版本。",
            version = VERSION
        );
        conn.out.push_raw(&json!({ "id": id, "error": message }));
    }
}

/// `ssh.open`：有同名的会话就接上，没有就起 ssh 连过去（见 [`crate::sshx`]）。
fn open_ssh(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: &SshOpen) -> Result<()> {
    if !params.key.starts_with(protocol::SSH_KEY) {
        return Err(bad_param("key"));
    }
    let size = Size::new(params.cols, params.rows);
    let created = shared
        .terms
        .open_ssh(&params.key, size, conn.caller(id), &conn.out, || {
            let helper = own_exe()?;
            let store = shared.workspaces.get();
            // 请求里带的优先（本机的 Kuai 从系统的凭据管理器取的），没带的用这台电脑存的
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets());
            secrets.extend(params.secrets.clone());
            crate::sshx::plan(
                &store,
                &params.host,
                params.dir.as_deref(),
                &secrets,
                conn.id,
                &term_env(shared, conn),
                (&helper, &shared.ssh_run_dir()),
            )
        })?;
    if let Some(session) = created {
        let shared = shared.clone();
        crate::sshx::watch(session, move |session| ssh_connected(&shared, session));
    }
    Ok(())
}

/// SSH 会话连上了目标主机：记下时刻；主机设了连接后运行的快捷命令，等提示符出来替用户输入。
fn ssh_connected(shared: &Shared, session: &Arc<crate::term::Session>) {
    let Some(host) = session.ssh.as_ref().map(|link| link.host().to_string()) else {
        return;
    };
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let touch = fr_core::store::Op::TouchHost {
        id: host.clone(),
        at,
    };
    let store = match shared.workspaces.apply(&[touch]) {
        Ok(store) => store,
        Err(err) => {
            crate::daemon::log(&format!("{err:#}"));
            return;
        }
    };
    let command = store
        .host(&host)
        .and_then(|host| host.run.as_deref())
        .and_then(|id| store.snippets.iter().find(|snippet| snippet.id == id))
        .map(|snippet| snippet.command.trim().to_string())
        .filter(|command| !command.is_empty());
    let Some(command) = command else {
        return;
    };
    // 屏幕上有了字、又停了一会儿：提示符出来了。等不到（10 秒）也照样输入
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && session.is_alive() {
        let settled = session
            .glance()
            .quiet
            .is_some_and(|quiet| quiet >= Duration::from_millis(400));
        if settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    session.input(format!("{command}\r").into_bytes());
}

/// `term.capture`、`term.send`、`term.keys`。
fn term_request(shared: &Shared, request: Request) -> Result<Value> {
    let session = |term: &str| {
        (shared.terms.get(term))
            .ok_or_else(|| ApiError::not_found(tr("未找到终端会话（可能已结束）")))
    };
    match request.method.as_str() {
        m::TERM_CAPTURE => {
            let ask: TermCapture = serde_json::from_value(request.params).map_err(bad)?;
            Ok(json!({ "text": session(&ask.term)?.capture(&ask) }))
        }
        m::TERM_SEND => {
            let ask: TermSend = serde_json::from_value(request.params).map_err(bad)?;
            session(&ask.term)?.send(&ask.text, ask.paste, ask.enter);
            Ok(json!({}))
        }
        _ => {
            let ask: TermKeys = serde_json::from_value(request.params).map_err(bad)?;
            session(&ask.term)?.keys(&ask.keys)?;
            Ok(json!({}))
        }
    }
}

/// `daemon.log`：不跟着时回一次；跟着时先推已有的，之后新写的接着推，直到取消或断开。
fn daemon_log(conn: &Arc<Conn>, id: u64, params: Value) {
    let ask = match serde_json::from_value::<LogAsk>(params) {
        Ok(ask) => ask,
        Err(err) => return conn.reply(id, Err(bad(err))),
    };
    // 先登记再起线程：马上来的取消也停得下
    let stop = Arc::new(AtomicBool::new(false));
    if ask.follow {
        (conn.running.lock().unwrap()).insert(id, Stop::Flag(stop.clone()));
    }
    let conn = conn.clone();
    spawn(move || {
        let chunk = |lines| Response {
            id,
            chunk: true,
            result: serde_json::to_value(LogLines { lines }).ok(),
            ..Default::default()
        };
        let read = crate::daemon::Paths::new()
            .map(|paths| paths.log())
            .and_then(|path| Ok((crate::inspect::read(&path, &ask)?, path)));
        match read {
            Err(err) => conn.reply(id, Err(err)),
            Ok(((lines, _, _), _)) if !ask.follow => {
                conn.reply(id, Ok(json!(LogLines { lines })));
            }
            Ok(((lines, offset, last), path)) => {
                conn.send(&chunk(lines), &[]);
                crate::inspect::follow(&path, offset, ask.since, last, &stop, |lines| {
                    conn.send(&chunk(lines), &[]);
                    !conn.out.is_closed()
                });
            }
        }
        conn.running.lock().unwrap().remove(&id);
    });
}

/// `ssh.import`：读出候选；`apply` 时把勾选的存进主机表（主机表这期间被改过就回 `conflict`），
/// 密码存进这台主机的密码文件。
fn ssh_import(shared: &Shared, params: &Value) -> Result<Value> {
    use fr_core::protocol::{ImportSource, SshImportAsk, SshImported};
    use fr_core::ssh_import::{self, Candidate};
    let ask: SshImportAsk = serde_json::from_value(params.clone()).map_err(bad)?;
    let (mut items, skipped) = match ask.source {
        ImportSource::SshConfig => {
            let hosts = crate::sshx::config::hosts().into_iter();
            (hosts.map(ssh_import::from_config).collect(), 0)
        }
        ImportSource::Electerm => ssh_import::parse_electerm(&ask.text).ok_or_else(|| {
            ApiError::new(
                ErrorCode::BadRequest,
                tr("所选文件不是 electerm 导出的书签"),
            )
        })?,
    };
    let store = shared.workspaces.get();
    ssh_import::settle(&mut items, &store.hosts);
    let mut done = SshImported {
        skipped,
        ..SshImported::default()
    };
    if ask.apply {
        let picked: Vec<Candidate> = match &ask.picks {
            Some(picks) => (picks.iter())
                .map(|&at| items.get(at).cloned().ok_or_else(|| bad_param("picks")))
                .collect::<Result<_>>()?,
            None => items.iter().filter(|item| item.on).cloned().collect(),
        };
        let picked: Vec<Candidate> = picked.into_iter().filter(|item| !item.exists).collect();
        let plan = ssh_import::plan(&store, &picked, |_| false);
        for op in &plan.ops {
            match op {
                fr_core::store::Op::PutGroup { .. } => done.groups += 1,
                _ => done.hosts += 1,
            }
        }
        let after = shared.workspaces.apply_at(&plan.ops, Some(store.version))?;
        for (host, secret) in &plan.secrets {
            crate::sshx::secrets::set(&shared.ssh_secrets(), &host.id, Some(secret))?;
        }
        ssh_import::settle(&mut items, &after.hosts);
    }
    for item in &mut items {
        item.password = None;
    }
    done.items = items;
    Ok(serde_json::to_value(done)?)
}

/// 马上就有结果的那些方法。
fn simple(shared: &Shared, request: &Request) -> Result<Value> {
    let param = |name: &str| request.params.get(name).and_then(Value::as_str);
    match request.method.as_str() {
        // 只用来测往返延迟
        m::PING => Ok(json!({})),
        m::DAEMON_INFO => Ok(serde_json::to_value(shared.info())?),
        "state.get" => Ok(serde_json::to_value(shared.workspaces.get())?),
        m::SSH_SECRET_SET | m::SSH_SECRET_DELETE => {
            let host = param("host").filter(|host| !host.is_empty());
            let host = host.ok_or_else(|| bad_param("host"))?;
            let secret = match request.method == m::SSH_SECRET_SET {
                true => Some(param("secret").ok_or_else(|| bad_param("secret"))?),
                false => None,
            };
            let hosts = crate::sshx::secrets::set(&shared.ssh_secrets(), host, secret)?;
            Ok(json!({ "items": hosts }))
        }
        m::SSH_SECRET_LIST => {
            let saved = crate::sshx::secrets::load(&shared.ssh_secrets());
            Ok(json!({ "items": saved.into_keys().collect::<Vec<_>>() }))
        }
        m::SSH_FORWARD_STATES => Ok(json!({ "items": shared.forwards.states() })),
        m::SSH_CONFIG_LIST => Ok(json!({ "items": crate::sshx::config::hosts() })),
        "term.record" => {
            let session = shared.terms.get(param("term").unwrap_or_default());
            let session = session.ok_or_else(|| gone(tr("终端已结束")))?;
            let on = request.params.get("on").and_then(Value::as_bool);
            // 文件名用主机的名字；主机表里已经没有的用 id
            let host = session.ssh.as_ref().map(|link| link.host().to_string());
            let host = host.unwrap_or_default();
            let name = match shared.workspaces.get().host_route(&host) {
                Ok((target, _)) if !target.name.trim().is_empty() => target.name,
                _ => host,
            };
            Ok(serde_json::to_value(
                session.record(on.unwrap_or(false), &name)?,
            )?)
        }
        "task.get" => Ok(serde_json::to_value(shared.tasks.get())?),
        "daemon.status" => Ok(serde_json::to_value(shared.status())?),
        "autostart.set" => {
            let on = request
                .params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            crate::autostart::set(on)?;
            Ok(serde_json::to_value(shared.status())?)
        }
        "dir.list" => Ok(serde_json::to_value(crate::dirs::list_dir(
            param("path").unwrap_or(""),
            request
                .params
                .get("hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )?)?),
        m::ARCHIVE_LIST => Ok(json!({ "items": shared.archive.list() })),
        m::DROP_LIST => Ok(json!({ "items": files::list(&shared.drop_dir) })),
        m::DROP_DELETE => {
            files::delete(&shared.drop_dir, &required(&request.params, "name")?)?;
            Ok(json!({}))
        }
        m::DAEMON_PATHS => Ok(json!({ "items": crate::inspect::paths(shared) })),
        m::SSH_IMPORT => ssh_import(shared, &request.params),
        m::TERM_PROGRAMS => Ok(json!({
            "items": shared.terms.programs(param("term").unwrap_or_default())
        })),
        other => Err(unknown(other)),
    }
}

/// 对话会话的请求。要启动程序、读文件的放到自己的线程里。
fn agent_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request, method: &str) {
    use fr_core::agent;
    let id = request.id;
    let text = |name: &str| {
        request
            .params
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let agents = shared.agents.clone();
    let reply = |result: Result<()>| conn.reply(id, result.map(|()| json!({})));
    match method {
        "chat.watch" => match agents.watch(conn.id, id, &text("id"), &conn.out) {
            Ok(true) => {}
            // 归档了的：整份推完就结束
            Ok(false) => conn.reply(id, Ok(json!({}))),
            Err(err) => conn.reply(id, Err(err)),
        },
        "chat.cancel" => reply(agents.stop(&text("id"))),
        "chat.set" => reply(
            serde_json::from_value::<agent::Set>(request.params.clone())
                .map_err(bad)
                .and_then(|set| agents.set(set)),
        ),
        "chat.history" => conn.reply(
            id,
            serde_json::from_value::<agent::HistoryAsk>(request.params.clone())
                .map_err(bad)
                .and_then(|ask| agents.history(&ask))
                .and_then(|history| Ok(serde_json::to_value(history)?)),
        ),
        "chat.image" => {
            let (session, image) = (text("id"), text("image"));
            let conn = conn.clone();
            spawn(move || match agents.image(&session, &image) {
                Ok((mime, bytes)) => {
                    let response = Response {
                        id,
                        result: Some(json!({ "mime": mime })),
                        bytes: bytes.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&response, &bytes);
                }
                Err(err) => conn.reply(id, Err(err)),
            });
        }
        _ => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let method = method.to_string();
            let params = request.params;
            spawn(move || {
                let result: Result<Value> = match method.as_str() {
                    "chat.open" => serde_json::from_value::<agent::Open>(params)
                        .map_err(bad)
                        .and_then(|open| agents.open(open, Some(&shared.archive)))
                        .and_then(|id| Ok(serde_json::to_value(agent::Opened { id })?)),
                    "chat.send" => serde_json::from_value::<agent::Send>(params)
                        .map_err(bad)
                        .and_then(|send| agents.send(send))
                        .map(|()| json!({})),
                    "chat.answer" => serde_json::from_value::<agent::Answer>(params)
                        .map_err(bad)
                        .and_then(|answer| agents.answer(answer))
                        .map(|()| json!({})),
                    "chat.caps" => serde_json::from_value::<agent::CapsAsk>(params)
                        .map_err(bad)
                        .and_then(|ask| agents.caps(&ask))
                        .and_then(|caps| Ok(serde_json::to_value(caps)?)),
                    "chat.files" => serde_json::from_value::<agent::FilesAsk>(params)
                        .map_err(bad)
                        .and_then(|ask| crate::agent::files(&ask))
                        .and_then(|files| Ok(serde_json::to_value(files)?)),
                    "quota.get" => serde_json::from_value::<fr_core::quota::QuotaAsk>(params)
                        .map_err(bad)
                        .map(|ask| crate::agent::quota::get(&ask))
                        .and_then(|quota| Ok(serde_json::to_value(quota)?)),
                    other => Err(unknown(other)),
                };
                conn.reply(id, result);
            });
        }
    }
}

/// SSH 页的端口转发（见 [`crate::sshx::forward`]）。
fn ssh_forward_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) -> Result<Value> {
    use fr_core::store::Op;
    let id = request.id;
    let ask: fr_core::protocol::ForwardAsk = serde_json::from_value(request.params).map_err(bad)?;
    let store = shared.workspaces.get();
    let saved = store.forwards.iter().find(|forward| forward.id == ask.id);
    let mut forward = saved.cloned().ok_or_else(|| gone(tr("未找到端口转发")))?;
    match request.method.as_str() {
        m::SSH_FORWARD_START | m::SSH_FORWARD_STOP => {
            forward.on = request.method == m::SSH_FORWARD_START;
            let store = shared.workspaces.apply(&[Op::PutForward { forward }])?;
            // 上次没连上的不留着：重新起，要密码时问这个客户端
            shared.forwards.forget(&ask.id);
            shared.sync_forwards(Some((conn, ask.secrets)));
            Ok(serde_json::to_value(store)?)
        }
        "ssh.forward.open" => {
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets());
            secrets.extend(ask.secrets);
            let dial = crate::sshx::sftp::Dial {
                store,
                secrets,
                conn: conn.id,
                env: conn.env(),
                helper: own_exe()?,
                run: shared.ssh_run_dir(),
            };
            // 取消（`cancel`、客户端断开）时结束它
            let spawned =
                |killer| drop(conn.running.lock().unwrap().insert(id, Stop::Kill(killer)));
            let mut up = |port: u16| {
                let opened = Response {
                    id,
                    chunk: true,
                    result: Some(json!({ "port": port })),
                    ..Default::default()
                };
                conn.send(&opened, &[]);
            };
            let ended = crate::sshx::forward::open(&dial, &forward, &spawned, &mut up);
            conn.running.lock().unwrap().remove(&id);
            ended.map(|()| json!({}))
        }
        other => Err(unknown(other)),
    }
}

/// 主机的负载（见 [`crate::sshx::load`]）：每一轮回一份，ssh 结束了才算完。
fn ssh_load_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) -> Result<Value> {
    let id = request.id;
    let ask: fr_core::protocol::SshLoadAsk = serde_json::from_value(request.params).map_err(bad)?;
    let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets());
    secrets.extend(ask.secrets);
    let dial = crate::sshx::sftp::Dial {
        store: shared.workspaces.get(),
        secrets,
        conn: conn.id,
        env: conn.env(),
        helper: own_exe()?,
        run: shared.ssh_run_dir(),
    };
    // 取消（`cancel`、客户端断开）时结束它
    let spawned = |killer| drop(conn.running.lock().unwrap().insert(id, Stop::Kill(killer)));
    let mut each = |load: fr_core::protocol::SshLoad| {
        let round = Response {
            id,
            chunk: true,
            result: serde_json::to_value(load).ok(),
            ..Default::default()
        };
        conn.send(&round, &[]);
    };
    let ended = crate::sshx::load::watch(&dial, &ask.host, &spawned, &mut each);
    conn.running.lock().unwrap().remove(&id);
    ended.map(|supported| json!({ "supported": supported }))
}

/// SSH 页的「密钥」（见 [`crate::sshx::keys`]）：装到主机以外的都返回新的一份。
fn ssh_key_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: &[u8],
) -> Result<Value> {
    use crate::sshx::keys;
    let ask: fr_core::protocol::SshKeyAsk = serde_json::from_value(request.params).map_err(bad)?;
    let dir = keys::dir();
    match request.method.as_str() {
        "ssh.key.list" => {}
        "ssh.key.create" => keys::generate(&dir, &ask.name, &ask.kind, &ask.passphrase)?,
        "ssh.key.import" => keys::import(&dir, &ask.name, payload, &ask.public)?,
        "ssh.key.install" => {
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets());
            secrets.extend(ask.secrets);
            let dial = crate::sshx::sftp::Dial {
                store: shared.workspaces.get(),
                secrets,
                conn: conn.id,
                env: conn.env(),
                helper: own_exe()?,
                run: shared.ssh_run_dir(),
            };
            keys::install(&dial, &dir, &ask.name, &ask.host)?;
            return Ok(json!({}));
        }
        other => return Err(unknown(other)),
    }
    Ok(json!({ "items": keys::list(&dir) }))
}

/// SSH 页的「文件」：主机上的经 SFTP，这台电脑自己的直接读写。
fn sftp_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: &[u8],
) -> Result<(Value, Vec<u8>)> {
    use crate::sshx::sftp;
    use fr_core::protocol::{SftpAsk, SftpCopy, SftpHandle};
    let id = request.id;
    let done = |result: Value| Ok((result, Vec::new()));
    let pool = &conn.sftp;
    // 打开着的文件：不用再连
    if matches!(
        request.method.as_str(),
        "sftp.read" | "sftp.write" | "sftp.close"
    ) {
        let ask: SftpHandle = serde_json::from_value(request.params).map_err(bad)?;
        return match request.method.as_str() {
            "sftp.read" => Ok((json!({}), sftp::read(pool, ask.handle)?)),
            "sftp.write" => sftp::write(pool, ask.handle, payload).and_then(|()| done(json!({}))),
            _ => sftp::close(pool, ask.handle, ask.from.as_ref()).and_then(|()| done(json!({}))),
        };
    }
    // 这台电脑存着的密码，加上客户端带来的（本机的 Kuai 从系统的凭据管理器取的）
    let dial = |carried| {
        let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets());
        secrets.extend(conn.sftp.remember(carried));
        Ok::<_, anyhow::Error>(sftp::Dial {
            store: shared.workspaces.get(),
            secrets,
            conn: conn.id,
            env: conn.env(),
            helper: own_exe()?,
            run: shared.ssh_run_dir(),
        })
    };
    if request.method == "sftp.copy" {
        let mut ask: SftpCopy = serde_json::from_value(request.params).map_err(bad)?;
        let dial = dial(std::mem::take(&mut ask.secrets))?;
        let job = pool.begin(id);
        let mut progress = |step| {
            let update = Response {
                id,
                chunk: true,
                result: Some(json!(step)),
                ..Default::default()
            };
            // 只留最新的一条：对方收得慢时不越积越多
            conn.out.push_latest(id, &update, &[]);
        };
        let (files, bytes) = sftp::copy(pool, &dial, &ask, &job, &mut progress)?;
        return done(json!({ "files": files, "bytes": bytes }));
    }
    let mut ask: SftpAsk = serde_json::from_value(request.params).map_err(bad)?;
    let dial = dial(std::mem::take(&mut ask.secrets))?;
    let place = &ask.place;
    let result = match request.method.as_str() {
        "sftp.list" => serde_json::to_value(sftp::list(pool, &dial, place)?)?,
        "sftp.stat" => json!({ "entry": sftp::stat(pool, &dial, place)? }),
        "sftp.mkdir" => sftp::mkdir(pool, &dial, place).map(|()| json!({}))?,
        "sftp.remove" => sftp::remove(pool, &dial, place).map(|()| json!({}))?,
        "sftp.rename" => {
            let to = ask.to.as_deref().ok_or_else(|| bad_param("to"))?;
            sftp::rename(pool, &dial, place, to, ask.replace).map(|()| json!({}))?
        }
        "sftp.chmod" => {
            let mode = ask.mode.ok_or_else(|| bad_param("mode"))?;
            sftp::chmod(pool, &dial, place, mode).map(|()| json!({}))?
        }
        "sftp.open" => {
            let (handle, entry) = sftp::open(pool, &dial, place, ask.write)?;
            json!({ "handle": handle, "entry": entry })
        }
        other => return Err(unknown(other)),
    };
    done(result)
}

/// 仓库里的文件（文件页用）：返回结果和跟在后面的原始字节。
fn fs_request(request: Request, payload: &[u8]) -> Result<(Value, Vec<u8>)> {
    use fr_core::files;
    let text = |name: &str| {
        request
            .params
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let number = |name: &str| request.params.get(name).and_then(Value::as_u64);
    let flag = |name: &str| request.params.get(name).and_then(Value::as_bool) == Some(true);
    let (repo, path) = (text("repo"), text("path"));
    let done = |result: Value| Ok((result, Vec::new()));
    // 只认仓库里的（本机网页服务、Markdown 预览读的）
    let confine = flag("confine");
    match request.method.as_str() {
        "fs.list" if confine => done(json!({ "items": files::list_confined(repo, path)? })),
        "fs.list" => done(json!({ "items": files::list_with(repo, path, flag("all"))? })),
        "repo.subrepos" => done(serde_json::to_value(files::find_repos(repo)?)?),
        "fs.stat" if confine => done(serde_json::to_value(files::stat_confined(repo, path)?)?),
        "fs.stat" => done(serde_json::to_value(files::stat(repo, path)?)?),
        "fs.read" => {
            let (offset, len) = (number("offset").unwrap_or(0), number("len"));
            let len = len.unwrap_or(files::READ_MAX);
            let read = match confine {
                true => files::read_confined,
                false => files::read,
            };
            let (stat, bytes) = read(repo, path, offset, len, number("whole"))?;
            Ok((serde_json::to_value(stat)?, bytes))
        }
        "fs.write" => {
            let params: FsWrite = serde_json::from_value(request.params.clone()).map_err(bad)?;
            done(serde_json::to_value(files::write(&params, payload)?)?)
        }
        "fs.mkdir" => files::make_dir(repo, path).and_then(|()| done(json!({}))),
        "fs.sync" => done(serde_json::to_value(files::sync(repo, path)?)?),
        "fs.remove" => match (text("kind"), flag("shallow")) {
            ("file", _) => files::remove_kind(repo, path, false),
            ("dir", _) => files::remove_kind(repo, path, true),
            (_, true) => files::remove_shallow(repo, path),
            (_, false) => files::remove(repo, path),
        }
        .and_then(|()| done(json!({}))),
        "fs.rename" => match flag("replace") {
            true => files::rename_over(repo, path, text("to")),
            false => files::rename(repo, path, text("to")),
        }
        .and_then(|()| done(json!({}))),
        "fs.pwrite" if flag("append") => {
            done(serde_json::to_value(files::append(repo, path, payload)?)?)
        }
        "fs.pwrite" => {
            let offset = number("offset").unwrap_or(0);
            let stat = files::write_at(repo, path, offset, payload, flag("create"))?;
            done(serde_json::to_value(stat)?)
        }
        "fs.chmod" => {
            let mode = number("mode").ok_or_else(|| bad_param("mode"))?;
            done(serde_json::to_value(files::set_mode(
                repo,
                path,
                mode as u32,
            )?)?)
        }
        "fs.resize" => {
            let size = number("size").ok_or_else(|| bad_param("size"))?;
            done(serde_json::to_value(files::resize(
                repo,
                path,
                size,
                flag("new"),
            )?)?)
        }
        "fs.touch" => {
            let mtime = number("mtime").ok_or_else(|| bad_param("mtime"))?;
            done(serde_json::to_value(files::set_mtime(repo, path, mtime)?)?)
        }
        "fs.space" => done(serde_json::to_value(files::space(repo)?)?),
        other => return Err(unknown(other)),
    }
}

fn term_params(request: &Request) -> Result<TermParams> {
    serde_json::from_value(request.params.clone()).map_err(bad)
}

/// 终端里的 shell 多带的环境变量：这条连接转发了 ssh-agent 的话，给它一个不随连接变的地址。
fn term_env(shared: &Shared, conn: &Conn) -> Vec<(String, String)> {
    let sock = conn.auth_sock.lock().unwrap().clone();
    let stable = match (&shared.control, sock) {
        (Some(control), Some(sock)) => control.auth_sock(&sock),
        (_, sock) => sock,
    };
    stable
        .map(|sock| vec![("SSH_AUTH_SOCK".to_string(), sock)])
        .unwrap_or_default()
}

/// 启动 git，在单独的线程里收输出，处理请求的线程接着读下一个请求。
fn start_git(conn: &Arc<Conn>, request: Request, payload: Vec<u8>) {
    let id = request.id;
    let params: GitParams = match serde_json::from_value(request.params).map_err(bad) {
        Ok(params) => params,
        Err(err) => return conn.reply(id, Err(err)),
    };
    let stdin = (request.bytes > 0).then_some(payload);
    let on_stderr: Option<OnStderr> = (params.stream && params.progress).then(|| {
        let out = conn.out.clone();
        Box::new(move |chunk: &[u8]| {
            let header = Response {
                id,
                chunk: true,
                err: true,
                bytes: chunk.len() as u64,
                ..Default::default()
            };
            out.send(&header, chunk);
        }) as OnStderr
    });
    let spawned = exec::spawn_env(
        Path::new(&params.repo),
        &params.args,
        stdin,
        on_stderr,
        &conn.env(),
    );
    let (process, killer) = match spawned {
        Ok(started) => started,
        Err(err) => return conn.reply(id, Err(err)),
    };
    conn.running.lock().unwrap().insert(id, Stop::Kill(killer));

    let conn = conn.clone();
    spawn(move || {
        let outcome = if params.stream {
            process
                .finish(|chunk| {
                    let header = Response {
                        id,
                        chunk: true,
                        bytes: chunk.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&header, chunk);
                })
                .map(|finished| (finished, Vec::new()))
        } else {
            process
                .collect()
                .map(|(stdout, finished)| (finished, stdout))
        };
        conn.running.lock().unwrap().remove(&id);
        match outcome {
            Ok((finished, stdout)) => {
                let result = GitResult {
                    code: finished.code,
                    stderr: finished.stderr,
                    ms: finished.elapsed.as_millis() as u64,
                };
                let response = Response {
                    id,
                    result: Some(serde_json::to_value(result).unwrap_or_default()),
                    bytes: stdout.len() as u64,
                    ..Default::default()
                };
                conn.send(&response, &stdout);
            }
            Err(err) => conn.reply(id, Err(err)),
        }
    });
}

/// 这台电脑上 git 的版本（`git --version` 的输出，没有 git 为空）。每次握手都重新问：常驻进程一直在，主机上
/// 升级了 git，新连上的客户端要看到新的版本（Git 页按它核对最低版本，见
/// `fr_core::git::MIN_VERSION`）。不开窗口：Windows 上常驻进程没有控制台，起的 git 会新开一个，
/// 桌面上闪一下（默认终端是 Windows Terminal 时，远程桌面断开着还会留下接不上的控制台进程），
/// 命令行每条命令都握一次手。
fn git_version() -> String {
    let mut cmd = Command::new("git");
    fr_core::ssh::no_window(&mut cmd);
    cmd.arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::tests::fake_registry;
    use fr_core::events::StateFeed;
    use fr_core::protocol::{TermExit, TermOpened};
    use fr_core::store::Store;
    use std::io::{PipeReader, PipeWriter};

    /// 测试里的一个客户端：往 `to` 写请求，从 `from` 读响应。
    struct Client {
        to: PipeWriter,
        from: BufReader<PipeReader>,
        next: u64,
    }

    fn connect(shared: &Arc<Shared>) -> Client {
        let (request_reader, request_writer) = std::io::pipe().unwrap();
        let (response_reader, response_writer) = std::io::pipe().unwrap();
        let shared = shared.clone();
        std::thread::spawn(move || serve(&shared, request_reader, response_writer));
        Client {
            to: request_writer,
            from: BufReader::new(response_reader),
            next: 1,
        }
    }

    impl Client {
        fn send(&mut self, method: &str, params: Value, payload: &[u8]) -> u64 {
            let id = self.next;
            self.next += 1;
            let request = Request {
                id,
                method: method.into(),
                params,
                bytes: payload.len() as u64,
            };
            protocol::write_message(&mut self.to, &request, payload).unwrap();
            id
        }

        fn next(&mut self) -> (Response, Vec<u8>) {
            protocol::read_message::<_, Response>(&mut self.from)
                .unwrap()
                .expect("连接关了")
        }

        /// 下一条消息照原样读（不是 v1 格式的）。
        fn next_raw(&mut self) -> Value {
            use std::io::BufRead as _;
            let mut line = String::new();
            self.from.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        }

        fn call(&mut self, method: &str, params: Value) -> Value {
            let id = self.send(method, params, &[]);
            let (response, _) = self.next();
            assert_eq!(response.id, id);
            assert_eq!(response.error, None);
            response.result.unwrap()
        }
    }

    fn wait_until(what: &str, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !check() {
            assert!(Instant::now() < deadline, "等不到：{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 仓库目录删掉了：监听以出错结束，客户端过一会儿重新装。原来一直挂在原来那个目录上，之后在
    /// 原处恢复的仓库再怎么改也不通知，客户端也不知道。
    #[test]
    fn 仓库目录没了_监听以出错结束() {
        let dir = files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        fr_core::git::run(&repo, &["init", "-q"]).unwrap();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        let id = client.send("repo.watch", json!({ "repo": repo.to_string_lossy() }), &[]);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || while tx.send(client.next().0).is_ok() {});
        // 等监听装好
        std::thread::sleep(Duration::from_millis(800));
        std::fs::write(repo.join("src/a.txt"), "1").unwrap();
        let changed = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((changed.id, changed.chunk), (id, true));

        // Windows 上刚退出的 git、杀毒可能还开着里面的文件，多试几次
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Err(err) = std::fs::remove_dir_all(&repo) {
            assert!(Instant::now() < deadline, "删不掉仓库目录：{err}");
            std::thread::sleep(Duration::from_millis(100));
        }
        let ended = loop {
            let response = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("仓库目录删掉以后监听没有结束");
            if !response.chunk {
                break response;
            }
        };
        assert_eq!(ended.id, id);
        let error = ended.error.map(|err| err.message).unwrap_or_default();
        assert!(error.contains("repo"), "{error}");
    }

    #[test]
    fn 握手和未知方法() {
        let dir = files::tests::TempDir::new();
        let file = dir.0.join("kuai").join("workspaces.json");
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(file.clone()),
        );
        let mut client = connect(&shared);
        // 1.x 的 Kuai：错误写成一句话（它读不了对象），叫它更新
        client.send("hello", json!({ "protocol": 28 }), &[]);
        let old = client.next_raw();
        let said = old["error"].as_str().unwrap_or_default();
        assert!(said.contains("2.0"), "{old}");
        // 1.x 的转接程序：`info` 带它要的 `protocol`，`bridge` 不回
        client.send("info", json!({}), &[]);
        let info = client.next_raw();
        assert_eq!(info["result"]["build"], "1.0.0-abc");
        assert_eq!(info["result"]["protocol"], 0);
        client.send("bridge", json!({ "auth_sock": null }), &[]);
        // 没说主版本的：回 unsupported
        client.send("hello", json!({}), &[]);
        let error = client.next().0.error.expect("没说主版本的握手应当失败");
        assert_eq!(error.code, ErrorCode::Unsupported);
        let hello: Hello =
            serde_json::from_value(client.call("hello", json!({ "api": 1, "lang": "en" })))
                .unwrap();
        assert_eq!(hello.api, protocol::API);
        assert_eq!(hello.capabilities, [protocol::CAP_PROXY]);
        assert_eq!(hello.build, "1.0.0-abc");
        assert!(!hello.daemon);
        // 这台电脑的标识：和状态文件放在一起的那个，再握手一次还是它
        assert_eq!(hello.machine, fr_core::store::machine_id(&file).unwrap());
        let again: Hello =
            serde_json::from_value(connect(&shared).call("hello", json!({ "api": 1 }))).unwrap();
        assert_eq!(again.machine, hello.machine);
        let id = client.send("没有这个方法", json!({}), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        // 握手时说了英文：错误照英文写
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::UnknownMethod);
        assert!(
            error.message.starts_with("Unknown method"),
            "{}",
            error.message
        );
        // 不是常驻进程：升级、退出都不行，但连接照常
        client.send("daemon.upgrade", json!({ "exe": "/x" }), &[]);
        assert!(client.next().0.error.is_some());
        client.call("ping", json!({}));
    }

    #[test]
    fn 画面_送字_按键() {
        let (terms, fakes) = fake_registry();
        let shared = Shared::new(terms, None, String::new());
        // 开终端的客户端接着终端、收输出；另一个只管调方法
        let mut opener = connect(&shared);
        let mut client = connect(&shared);
        let open = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
        opener.send("term.open", open, &[]);
        let opened: TermOpened = serde_json::from_value(opener.next().0.result.unwrap()).unwrap();
        let fake = fakes.lock().unwrap()[0].clone();
        wait_until("开始读输出", || fake.session.lock().unwrap().is_some());
        let session = fake.session.lock().unwrap().clone().unwrap();
        let term = opened.term.as_str();

        // 两行滚出了屏幕；屏幕上一行太长折成两行；开了括号粘贴和方向键的应用模式
        session.output(b"one\r\ntwo\r\nthree\r\n\x1b[31mred\x1b[m 01234567890123456789\r\n$ ");
        session.output(b"\x1b[?2004h\x1b[?1h");
        let capture = |client: &mut Client, more: Value| {
            let mut params = json!({ "term": term });
            params
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            client.call("term.capture", params)["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(
            capture(&mut client, json!({})),
            "three\nred 0123456789012345\n6789\n$"
        );
        assert_eq!(
            capture(&mut client, json!({ "join_wrapped": true })),
            "three\nred 01234567890123456789\n$"
        );
        assert_eq!(
            capture(&mut client, json!({ "area": "history" })),
            "one\ntwo"
        );
        let all = capture(&mut client, json!({ "area": "all", "tail": 2 }));
        assert_eq!(all, "6789\n$");
        let colored = capture(&mut client, json!({ "ansi": true }));
        assert!(
            colored.contains("\x1b[") && colored.contains("red"),
            "{colored:?}"
        );

        // 送字：包上括号粘贴，等一会儿再按回车
        let send = json!({ "term": term, "text": "a\nb", "enter": true });
        client.call("term.send", send);
        assert_eq!(
            std::mem::take(&mut *fake.written.lock().unwrap()),
            b"\x1b[200~a\nb\x1b[201~\r"
        );
        // 按键：方向键照应用模式发
        let keys = json!({ "term": term, "keys": ["Up", "Ctrl+C", "Enter"] });
        client.call("term.keys", keys);
        assert_eq!(
            std::mem::take(&mut *fake.written.lock().unwrap()),
            b"\x1bOA\x03\r"
        );
        // 有不认识的键名：一个也不按
        let bad = json!({ "term": term, "keys": ["Enter", "Hyper+X"] });
        client.send("term.keys", bad, &[]);
        let error = client.next().0.error.unwrap();
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert!(fake.written.lock().unwrap().is_empty());
        // 没有这个终端
        client.send("term.capture", json!({ "term": "t999" }), &[]);
        assert_eq!(client.next().0.error.unwrap().code, ErrorCode::NotFound);
    }

    #[test]
    fn 发进终端的文件_列出_删除() {
        let dir = files::tests::TempDir::new();
        let drop = dir.0.join("drop");
        std::fs::create_dir_all(&drop).unwrap();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            drop.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        std::fs::write(drop.join("shot.png"), b"png").unwrap();
        std::fs::write(drop.join(".kuai-1-1.part"), b"half").unwrap();
        std::fs::write(dir.0.join("outside.txt"), b"x").unwrap();
        let listed = client.call("drop.list", json!({}));
        let items: Vec<fr_core::protocol::DropFile> =
            serde_json::from_value(listed["items"].clone()).unwrap();
        assert_eq!(items.len(), 1, "没传完的不列");
        assert_eq!((items[0].name.as_str(), items[0].size), ("shot.png", 3));
        client.call("drop.delete", json!({ "name": "shot.png" }));
        assert!(!drop.join("shot.png").exists());
        // 删不了的：没有的、没传完的、目录外面的
        for name in ["shot.png", ".kuai-1-1.part", "../outside.txt"] {
            client.send("drop.delete", json!({ "name": name }), &[]);
            assert_eq!(
                client.next().0.error.unwrap().code,
                ErrorCode::NotFound,
                "{name}"
            );
        }
        assert!(drop.join(".kuai-1-1.part").exists() && dir.0.join("outside.txt").exists());
        // 归档、路径：单元测试不归档，路径里有这几样
        assert_eq!(client.call("archive.list", json!({}))["items"], json!([]));
        let paths = client.call("daemon.paths", json!({}));
        let names: Vec<&str> = (paths["items"].as_array().unwrap().iter())
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        for name in ["program", "root", "state", "tasks", "drop"] {
            assert!(names.contains(&name), "{name}: {names:?}");
        }
    }

    #[test]
    fn 导入_electerm_书签_先看再存_密码存在这台主机上() {
        let dir = files::tests::TempDir::new();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.join("drop"),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        let text = r#"{
          "bookmarkGroups": [{"id": "g1", "title": "生产", "bookmarkIds": ["b1", "b2"]}],
          "bookmarks": [
            {"id": "b1", "title": "web", "host": "198.51.100.1", "password": "pw"},
            {"id": "b2", "title": "串口", "type": "serial"}
          ]
        }"#;
        let ask = json!({ "source": "electerm", "text": text });
        let seen = client.call("ssh.import", ask.clone());
        assert_eq!(
            (seen["skipped"].as_u64(), seen["hosts"].as_u64()),
            (Some(1), Some(0))
        );
        assert_eq!(seen["items"][0]["name"], "web");
        assert!(
            seen["items"][0].get("password").is_none(),
            "回的候选里不带密码"
        );
        assert!(shared.workspaces.get().hosts.is_empty(), "只是看，不存");

        let mut apply = ask.clone();
        apply["apply"] = json!(true);
        let done = client.call("ssh.import", apply.clone());
        assert_eq!(
            (done["hosts"].as_u64(), done["groups"].as_u64()),
            (Some(1), Some(1))
        );
        assert_eq!(done["items"][0]["exists"], true);
        let store = shared.workspaces.get();
        let host = &store.hosts[0];
        assert_eq!(
            (host.name.as_str(), host.destination.as_str()),
            ("web", "198.51.100.1")
        );
        assert_eq!(store.groups[0].name, "生产");
        assert_eq!(host.group.as_deref(), Some(store.groups[0].id.as_str()));
        let saved = crate::sshx::secrets::load(&shared.ssh_secrets());
        assert_eq!(saved.get(&host.id).map(String::as_str), Some("pw"));
        // 再导一遍：已经有了，不再加
        let again = client.call("ssh.import", apply);
        assert_eq!(again["hosts"].as_u64(), Some(0));
        assert_eq!(shared.workspaces.get().hosts.len(), 1);
        // 不是书签文件
        let bad = json!({ "source": "electerm", "text": "{}" });
        client.send("ssh.import", bad, &[]);
        assert_eq!(client.next().0.error.unwrap().code, ErrorCode::BadRequest);
    }

    #[test]
    fn 两个客户端_一个断开_终端留着给另一个() {
        let (terms, fakes) = fake_registry();
        let shared = Shared::new(terms, None, String::new());
        let mut first = connect(&shared);
        let open = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
        let stream = first.send("term.open", open.clone(), &[]);
        let (response, _) = first.next();
        assert_eq!(response.id, stream);
        let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
        assert!(opened.created);
        let fake = fakes.lock().unwrap()[0].clone();
        // 「开好了」的回复比开始读输出早一步发出来（先接上再读，第一个字也不漏）
        wait_until("开始读输出", || fake.session.lock().unwrap().is_some());
        let session = fake.session.lock().unwrap().clone().unwrap();

        // 敲的字到了伪终端；输出回到客户端
        first.send("term.input", json!({ "term": opened.term }), b"echo hi\r");
        wait_until("输入写进伪终端", || {
            *fake.written.lock().unwrap() == b"echo hi\r"
        });
        session.output(b"hi\r\n");
        let (response, payload) = first.next();
        assert_eq!((response.id, response.chunk), (stream, true));
        assert_eq!(payload, b"hi\r\n");
        first.send(
            "term.resize",
            json!({ "term": opened.term, "cols": 33, "rows": 9 }),
            &[],
        );
        wait_until("改大小", || fake.size.lock().unwrap().is_some());
        let listed = first.call("session.list", json!({}));
        assert_eq!(listed["items"][0]["attached"], 1);
        assert_eq!(listed["items"][0]["cols"], 33);

        // 第一个客户端断开：会话还在，没人接着
        drop(first);
        wait_until("客户端断开", || shared.clients() == 0);
        assert_eq!(shared.terms.count(), 1);
        assert!(!*fake.killed.lock().unwrap());
        assert_eq!(shared.idle_for(), Duration::ZERO, "还有终端会话，不算闲着");

        // 第二个客户端用同一个名字开：接上原来的
        let mut second = connect(&shared);
        let stream = second.send("term.open", open, &[]);
        let (response, _) = second.next();
        let again: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!((again.term.clone(), again.created), (opened.term, false));
        // 还原屏幕的那一段
        let (response, payload) = second.next();
        assert!(response.chunk && !payload.is_empty());
        // 取消这个流：只是断开
        second.send("cancel", json!({ "id": stream }), &[]);
        wait_until("断开终端", || shared.terms.list()[0].attached == 0);
        // 再按编号接上，然后结束它
        let stream = second.send(
            "term.attach",
            json!({ "term": again.term, "cols": 20, "rows": 4 }),
            &[],
        );
        assert!(second.next().0.result.is_some());
        second.next();
        let closed = second.call("session.close", json!({ "id": again.term }));
        assert_eq!(closed["closed"], true);
        assert!(*fake.killed.lock().unwrap());
        session.finish(Some(0));
        let (response, _) = second.next();
        assert_eq!(response.id, stream);
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(exit.exit, Some(0));
        assert_eq!(shared.terms.count(), 0);
    }

    #[test]
    fn 传文件_分块传上来_断开时没传完的删掉() {
        let dir = files::tests::TempDir::new();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        // 第一块给名字，拿到编号
        let id = client.send(
            "fs.upload",
            json!({ "name": "说明 1.txt" }),
            "你好，".as_bytes(),
        );
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        let first = response.result.unwrap();
        assert_eq!(first["received"], 9);
        assert!(first.get("path").is_none());
        let upload = first["upload"].as_str().unwrap().to_string();
        let done = json!({ "upload": upload, "done": true });
        let id = client.send("fs.upload", done, "世界".as_bytes());
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        let last = response.result.unwrap();
        assert_eq!(last["received"], 15);
        let path = PathBuf::from(last["path"].as_str().unwrap());
        assert_eq!(path, dir.0.join("说明_1.txt"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "你好，世界");
        // 编号不对：回错误，连接照常
        client.send("fs.upload", json!({ "upload": "u99" }), b"x");
        assert!(client.next().0.error.is_some());
        // 传到一半客户端断开：没传完的不留
        client.send("fs.upload", json!({ "name": "half.bin" }), b"123");
        assert!(client.next().0.result.is_some());
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2);
        drop(client);
        wait_until("没传完的删掉", || {
            std::fs::read_dir(&dir.0).unwrap().count() == 1
        });
        assert!(path.exists());
    }

    #[test]
    fn 仓库里的文件_列_读_写_改名_删除_往里传() {
        let repo = files::tests::TempDir::new();
        std::fs::create_dir_all(repo.0.join(".git")).unwrap();
        let root = repo.0.to_str().unwrap().to_string();
        let (terms, _) = fake_registry();
        let shared = Shared::new(terms, None, String::new());
        let mut client = connect(&shared);
        let at = |path: &str| json!({ "repo": root, "path": path });

        // 新建，再按打开时的样子保存；拿旧的样子保存就是冲突
        let create = json!({ "repo": root, "path": "src/a.txt", "create": true });
        let id = client.send("fs.write", create, b"one");
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        let opened = response.result.unwrap()["stat"].clone();
        assert_eq!(opened["size"], 3);
        let save = json!({ "repo": root, "path": "src/a.txt", "expect": opened });
        client.send("fs.write", save.clone(), b"two!");
        assert!(client.next().0.result.unwrap().get("conflict").is_none());
        client.send("fs.write", save, b"three");
        assert_eq!(client.next().0.result.unwrap()["conflict"], true);

        // 仓库目录里面的仓库：给相对路径，node_modules 里的不报
        assert_eq!(client.call("repo.subrepos", at(""))["repos"], json!([]));
        std::fs::create_dir_all(repo.0.join("packages/plugin-a/.git")).unwrap();
        std::fs::create_dir_all(repo.0.join("node_modules/dep/.git")).unwrap();
        let found = client.call("repo.subrepos", at(""));
        assert_eq!(found["repos"], json!(["packages/plugin-a"]));
        assert!(found.get("truncated").is_none());
        std::fs::remove_dir_all(repo.0.join("packages")).unwrap();
        std::fs::remove_dir_all(repo.0.join("node_modules")).unwrap();

        // 列目录没有 .git；读带着文件现在的情况，可以只读一段
        let listed = client.call("fs.list", at(""));
        assert_eq!(listed["items"].as_array().unwrap().len(), 1);
        assert_eq!(listed["items"][0]["name"], "src");
        assert_eq!(listed["items"][0]["dir"], true);
        let id = client.send(
            "fs.read",
            json!({ "repo": root, "path": "src/a.txt", "offset": 1, "len": 2 }),
            &[],
        );
        let (response, payload) = client.next();
        assert_eq!(response.id, id);
        assert_eq!(response.result.unwrap()["size"], 4);
        assert_eq!(payload, b"wo");
        // 出仓库的路径、不存在的文件：回错误
        client.send("fs.read", at("../x"), &[]);
        assert!(client.next().0.error.is_some());
        assert_eq!(client.call("fs.stat", at("nope"))["exists"], false);

        // 往仓库里传：传完才出现正式的名字；已经有了、又没说要换，就不传
        let first = json!({ "repo": root, "path": "up/大 文件.bin" });
        client.send("fs.upload", first.clone(), b"12");
        let upload = client.next().0.result.unwrap()["upload"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!repo.0.join("up/大 文件.bin").exists());
        client.send(
            "fs.upload",
            json!({ "upload": upload, "done": true }),
            b"34",
        );
        let last = client.next().0.result.unwrap();
        assert_eq!(
            PathBuf::from(last["path"].as_str().unwrap()),
            repo.0.join("up/大 文件.bin")
        );
        assert_eq!(
            std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
            b"1234"
        );
        assert_eq!(std::fs::read_dir(repo.0.join("up")).unwrap().count(), 1);
        client.send("fs.upload", first, b"x");
        assert!(client.next().0.error.unwrap().message.contains("已存在"));
        let replace =
            json!({ "repo": root, "path": "up/大 文件.bin", "overwrite": true, "done": true });
        client.send("fs.upload", replace, b"new");
        assert!(client.next().0.result.is_some());
        assert_eq!(
            std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
            b"new"
        );

        // 映射到本机用的：按偏移写、截断、改时间、盘的大小、.git 也列、盖掉已有的、只删空目录
        let at_offset = |path: &str, offset: u64, create: bool| json!({ "repo": root, "path": path, "offset": offset, "create": create });
        client.send("fs.pwrite", at_offset("m/a.bin", 0, true), b"hello");
        assert!(client.next().0.error.is_some(), "目录不在不会顺手建");
        client.call("fs.mkdir", at("m"));
        client.send("fs.pwrite", at_offset("m/a.bin", 0, true), b"hello");
        assert_eq!(client.next().0.result.unwrap()["size"], 5);
        client.send("fs.pwrite", at_offset("m/a.bin", 3, false), b"LO!");
        assert_eq!(client.next().0.result.unwrap()["size"], 6);
        assert_eq!(std::fs::read(repo.0.join("m/a.bin")).unwrap(), b"helLO!");
        let resized = client.call(
            "fs.resize",
            json!({ "repo": root, "path": "m/a.bin", "size": 2 }),
        );
        assert_eq!(resized["size"], 2);
        client.send(
            "fs.resize",
            json!({ "repo": root, "path": "m/a.bin", "size": 0, "new": true }),
            &[],
        );
        assert!(client.next().0.error.unwrap().message.contains("已存在"));
        let touched = client.call(
            "fs.touch",
            json!({ "repo": root, "path": "m/a.bin", "mtime": 1_700_000_000_000u64 }),
        );
        assert_eq!(touched["mtime"], 1_700_000_000_000u64);
        assert!(client.call("fs.space", at(""))["total"].as_u64().unwrap() > 0);
        let all = client.call("fs.list", json!({ "repo": root, "path": "", "all": true }));
        let names: Vec<&str> = all["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&".git") && names.contains(&"m"));
        std::fs::write(repo.0.join("m/b.bin"), b"b").unwrap();
        let onto = json!({ "repo": root, "path": "m/a.bin", "to": "m/b.bin" });
        client.send("fs.rename", onto.clone(), &[]);
        assert!(client.next().0.error.is_some());
        let mut over = onto;
        over["replace"] = json!(true);
        client.call("fs.rename", over);
        assert_eq!(std::fs::read(repo.0.join("m/b.bin")).unwrap(), b"he");
        let shallow = |path: &str| json!({ "repo": root, "path": path, "shallow": true });
        client.send("fs.remove", shallow("m"), &[]);
        assert!(client.next().0.error.is_some(), "目录里有东西不删");
        client.call("fs.remove", shallow("m/b.bin"));
        client.call("fs.remove", shallow("m"));
        assert!(!repo.0.join("m").exists());

        // 追加（同一个文件的写入按收到的先后做，连着发的几段不乱）、改权限、按种类删
        client.call("fs.mkdir", at("n"));
        client.send("fs.pwrite", at_offset("n/log", 0, true), b"");
        assert!(client.next().0.result.is_some());
        let pieces: Vec<String> = (0..50).map(|n| format!("{n:02};")).collect();
        let append = json!({ "repo": root, "path": "n/log", "offset": 0, "append": true });
        for piece in &pieces {
            client.send("fs.pwrite", append.clone(), piece.as_bytes());
        }
        for _ in &pieces {
            assert!(client.next().0.result.is_some());
        }
        assert_eq!(
            std::fs::read_to_string(repo.0.join("n/log")).unwrap(),
            pieces.concat()
        );
        #[cfg(unix)]
        {
            let mode = json!({ "repo": root, "path": "n/log", "mode": 0o750 });
            assert_eq!(client.call("fs.chmod", mode)["mode"], 0o750);
        }
        let kind = |path: &str, kind: &str| json!({ "repo": root, "path": path, "kind": kind });
        client.send("fs.remove", kind("n/log", "dir"), &[]);
        assert!(client.next().0.error.is_some(), "说是目录的不删文件");
        client.call("fs.remove", kind("n/log", "file"));
        client.send("fs.remove", kind("n", "file"), &[]);
        assert!(client.next().0.error.is_some(), "说是文件的不删目录");
        client.call("fs.remove", kind("n", "dir"));
        assert!(!repo.0.join("n").exists());

        // 建目录、改名、删除
        client.call("fs.mkdir", at("docs/图"));
        client.call(
            "fs.rename",
            json!({ "repo": root, "path": "src/a.txt", "to": "docs/b.txt" }),
        );
        assert_eq!(std::fs::read(repo.0.join("docs/b.txt")).unwrap(), b"two!");
        client.call("fs.remove", at("docs"));
        assert!(!repo.0.join("docs").exists());
        client.send("fs.remove", at(""), &[]);
        assert!(client.next().0.error.is_some());
    }

    /// 订阅 `state` 推来的下一条，照做以后的整份。
    fn pushed_state(client: &mut Client, watch: u64, feed: &mut StateFeed) -> Store {
        let (response, _) = client.next();
        assert_eq!((response.id, response.chunk), (watch, true));
        let event = serde_json::from_value(response.result.unwrap()).unwrap();
        feed.apply(event).unwrap().clone()
    }

    #[test]
    fn 仓库和工作区_一边改了_订阅的都收到改动_存进文件() {
        let dir = files::tests::TempDir::new();
        let file = dir.0.join("kuai").join("workspaces.json");
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.clone(),
            Workspaces::new(file.clone()),
        );
        let mut first = connect(&shared);
        let mut second = connect(&shared);
        // 订阅：先收到快照（还没有文件，是空的）
        let watch = second.send("events.subscribe", json!({ "topics": ["state"] }), &[]);
        let mut feed = StateFeed::new(cfg!(windows));
        let mut pushed = |client: &mut Client| pushed_state(client, watch, &mut feed);
        assert_eq!(pushed(&mut second).version, 0);
        assert!(!file.exists(), "只是读，不写文件");

        // 第一个客户端改：回改完的整份；订阅的那个也收到。这台电脑上的仓库按这台的写法存
        // （Windows 上是反斜杠），这里给这台上的写法
        let repo = if cfg!(windows) {
            r"C:\data\wms"
        } else {
            "/data/wms"
        };
        let ops = json!({ "ops": [
            { "op": "add_workspace", "id": "w1", "name": "交付" },
            { "op": "add_to_workspace", "id": "w1", "repo": { "path": repo } },
        ]});
        let applied = first.call("state.apply", ops);
        assert_eq!(applied["version"], 1);
        assert_eq!(applied["repos"], json!([repo]));
        // 订阅的收到改动，照做以后和改完的一样
        let store = pushed(&mut second);
        assert_eq!(store.workspaces[0].name, "交付");
        assert_eq!(serde_json::to_value(&store).unwrap(), applied);
        // 存进了文件，别的进程读得到
        assert_eq!(fr_core::store::load(&file).version, 1);
        assert_eq!(first.call("state.get", json!({}))["version"], 1);

        // 做不了的改动：回错误，什么都不变，也不推
        let bad = json!({ "ops": [{ "op": "rename_workspace", "id": "没有", "name": "x" }] });
        let id = first.send("state.apply", bad, &[]);
        let (response, _) = first.next();
        assert_eq!(response.id, id);
        assert!(response.error.is_some());
        // 不订阅了：再改也不推给它
        second.send("cancel", json!({ "id": watch }), &[]);
        second.call("ping", json!({}));
        let rename = json!({ "ops": [{ "op": "rename_workspace", "id": "w1", "name": "WMS" }] });
        assert_eq!(first.call("state.apply", rename)["version"], 2);
        second.call("ping", json!({}));
    }

    #[test]
    fn 预设_存在这台电脑上_订阅的都收到() {
        let dir = files::tests::TempDir::new();
        let file = dir.0.join("kuai").join("workspaces.json");
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.clone(),
            Workspaces::new(file.clone()),
        );
        let mut first = connect(&shared);
        let mut second = connect(&shared);
        let watch = second.send("events.subscribe", json!({ "topics": ["state"] }), &[]);
        let mut feed = StateFeed::new(cfg!(windows));
        let mut pushed = |client: &mut Client| pushed_state(client, watch, &mut feed);
        pushed(&mut second);
        // 一台电脑旧设置里的预设第一次交过来：这台还没改过，整份用它
        let dev = json!({ "id": "custom-1", "name": "开发服务器", "command": "npm run dev" });
        let merge = json!({ "ops": [
            { "op": "merge_presets", "presets": [dev], "default": "custom-1" },
        ]});
        let applied = first.call("state.apply", merge.clone());
        assert_eq!(applied["presets"][0]["command"], "npm run dev");
        assert_eq!(applied["preset_default"], "custom-1");
        let store = pushed(&mut second);
        assert_eq!(store.presets.as_ref().unwrap()[0].id, "custom-1");
        // 再交一遍：没有变化，版本号不动
        assert_eq!(first.call("state.apply", merge)["version"], 1);
        // 整份换掉；存进了文件
        let test = json!({ "id": "custom-2", "name": "单元测试", "command": "cargo test" });
        let set =
            json!({ "ops": [{ "op": "set_presets", "presets": [dev, test], "default": "" }] });
        assert_eq!(first.call("state.apply", set)["version"], 2);
        let store = pushed(&mut second);
        assert_eq!(store.presets.as_ref().unwrap()[1].id, "custom-2");
        let saved = fr_core::store::load(&file);
        assert_eq!(saved.presets.map(|list| list.len()), Some(2));
        assert_eq!(saved.preset_default, "");
        // 恢复成内置的：不存列表
        let reset = json!({ "ops": [{ "op": "set_presets" }] });
        assert_eq!(first.call("state.apply", reset)["presets"], json!(null));
    }

    #[test]
    fn 开不了终端时回错误() {
        let shared = Shared::new(Registry::unsupported(), None, String::new());
        let mut client = connect(&shared);
        let id = client.send(
            "term.open",
            json!({ "key": "k", "cwd": "/nowhere", "cols": 80, "rows": 24 }),
            &[],
        );
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        assert!(response.error.unwrap().message.contains("/nowhere"));
        let id = client.send("term.attach", json!({ "term": "t9" }), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        assert!(response.error.is_some());
    }

    #[test]
    fn git_的输出照常回来() {
        let (terms, _) = fake_registry();
        let shared = Shared::new(terms, None, String::new());
        let mut client = connect(&shared);
        let id = client.send(
            "git.exec",
            json!({ "repo": ".", "args": ["--version"] }),
            &[],
        );
        let (response, payload) = client.next();
        assert_eq!(response.id, id);
        let result: GitResult = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(result.code, Some(0));
        assert!(String::from_utf8_lossy(&payload).starts_with("git version"));
    }

    /// 客户端取消 git 时不丢下请求，等这边回话（[`fr_channel`] 的 `git_cancellable` 靠它知道 git
    /// 真的退出了）：杀掉以后照常回一个结果，退出码是空的。
    #[test]
    fn 取消的_git_退出以后照常回话() {
        let (terms, _) = fake_registry();
        let shared = Shared::new(terms, None, String::new());
        let mut client = connect(&shared);
        let args = json!(["-c", "alias.slow=!sleep 60", "slow"]);
        let id = client.send("git.exec", json!({ "repo": ".", "args": args }), &[]);
        let started = Instant::now();
        wait_until("git 开始跑", || {
            shared
                .conns
                .lock()
                .unwrap()
                .values()
                .any(|conn| conn.running.lock().unwrap().contains_key(&id))
        });
        client.send("cancel", json!({ "id": id }), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        let result: GitResult = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_ne!(result.code, Some(0));
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// SSH 会话：主机存在这台电脑上；`ssh.open` 起的会话旧客户端看不到；日志里登录上了就
    /// 告诉接着的客户端、记下上次连接；ssh 出错结束时带着原因；主机删了，存着的密码不留。
    #[test]
    fn ssh_会话_连到哪一步_怎么断的() {
        use fr_core::protocol::SshBrief;
        let dir = files::tests::TempDir::new();
        let (terms, fakes) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        client.call("hello", json!({ "api": 1 }));
        let host = json!({
            "id": "web", "name": "web", "destination": "deploy@203.0.113.10",
        });
        let put = json!({ "ops": [{ "op": "put_host", "host": host }] });
        assert_eq!(client.call("state.apply", put)["hosts"][0]["id"], "web");
        let saved = client.call("ssh.secret.set", json!({ "host": "web", "secret": "pw" }));
        assert_eq!(saved["items"], json!(["web"]));

        // 没有这台主机：开不了
        let open = |host: &str| json!({ "host": host, "key": format!("ssh/{host}/1"), "cols": 20, "rows": 4 });
        let bad = client.send("ssh.open", open("gone"), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, bad);
        assert!(response.error.is_some());
        assert_eq!(shared.terms.count(), 0);

        let stream = client.send("ssh.open", open("web"), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, stream);
        let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
        assert!(opened.created);
        let brief = |response: Response| -> SshBrief {
            serde_json::from_value(response.result.unwrap()["ssh"].take()).unwrap()
        };
        let first = brief(client.next().0);
        assert_eq!(
            (first.host.as_str(), first.hops, first.connected),
            ("web", 1, false)
        );
        let fake = fakes.lock().unwrap()[0].clone();
        wait_until("开始读输出", || fake.session.lock().unwrap().is_some());
        let session = fake.session.lock().unwrap().clone().unwrap();

        // 终端列表里有它，标着是 SSH 会话
        let listed = client.call("session.list", json!({}));
        assert_eq!(listed["items"][0]["ssh"]["host"], "web");
        assert_eq!(listed["items"][0]["key"], "ssh/web/1");
        assert_eq!(listed["items"][0]["kind"], "ssh");

        // 日志里写了登录成功：告诉接着的客户端，记下上次连接
        let log = std::fs::read_dir(dir.0.join("run"))
            .unwrap()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .find(|path| path.extension().is_some_and(|ext| ext == "log"))
            .expect("没有日志文件");
        let ok = "Authenticated to 203.0.113.10 ([203.0.113.10]:22) using \"publickey\".\n";
        std::fs::write(&log, ok).unwrap();
        let connected = brief(client.next().0);
        assert!(connected.connected);
        assert_eq!(connected.stage, 1);
        wait_until("记下上次连接", || {
            shared.workspaces.get().recent.contains_key("web")
        });

        // ssh 自己出错结束：先是怎么断的，再是退出码
        let lost = format!("{ok}Timeout, server 203.0.113.10 not responding.\n");
        std::fs::write(&log, lost).unwrap();
        session.finish(Some(255));
        let last = brief(client.next().0);
        assert_eq!(
            last.reason.as_deref(),
            Some("Timeout, server 203.0.113.10 not responding.")
        );
        let (response, _) = client.next();
        assert_eq!(response.id, stream);
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!((exit.exit, exit.reason), (Some(255), last.reason));
        assert!(!log.exists(), "日志不留");

        // 主机删了：存着的密码不留
        let remove = json!({ "ops": [{ "op": "remove_host", "id": "web" }] });
        client.call("state.apply", remove);
        assert_eq!(
            client.call("ssh.secret.list", json!({}))["items"],
            json!([])
        );
    }
}
