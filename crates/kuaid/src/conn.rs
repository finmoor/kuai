//! 服务一个客户端：读它的请求，执行，把结果放进它的发送队列。
//!
//! 常驻时每条链路（一条 ssh 连接经转接程序接进来）一个线程跑 [`serve`]；`--stdio` 时就一个。一条链路
//! 通常就是一个客户端；别的电脑的 kuaid 连过来时，它那边的各个客户端共用这一条，各开一个虚拟连接
//! （`scope.open`），在这里各是一个 [`Conn`]。
//! 终端会话不属于哪个客户端，记在 [`Shared`] 里，客户端断开时只是从会话上断开。

use crate::sync::LockExt as _;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::agent::Agent::Agy;
use fr_core::events::{Subscribe, Topic};
use fr_core::exec::{self, Killer, OnStderr};
use fr_core::i18n::{Lang, tr};
use fr_core::protocol::{
    self, ARCHIVE_TERM, ApiError, Ask, DaemonInfo, DaemonStatus, ErrorCode, FilePut, FsWrite,
    GitResult, Hello, HelloAsk, HostForward, HostSecret, HostSecretSet, HostTest, LogAsk, LogLines,
    Request, Response, Scope, ScopeOpen, SecretKind, SshOpen, TermCapture, TermKeys, TermOpen,
    TermOpened, TermSend, method as m,
};
use fr_core::store::Store;
use fr_core::tf;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::VERSION;
use crate::archive::Archive;
use crate::dial::link::{Down, Sink};
use crate::dial::{Abort, Front, Hosts, Local, Tunnel};
use crate::events::Events;
use crate::files::{self, Uploads};
use crate::out::{Outbox, Wire};
use crate::relay::{Login, Relays};
use crate::secrets::Secrets;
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
    /// AI 干活时不让电脑睡眠
    pub awake: crate::awake::Awake,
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
            Box::new(crate::dial::Ssh),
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
        let runner = Box::new(crate::dial::Ssh);
        Self::build(terms, control, build, drop_dir, workspaces, archive, runner)
    }

    /// 同 [`Self::with_dirs`]，连主机时不经 ssh：起 ssh 的事交给 `runner`（测试用）。
    #[cfg(test)]
    pub fn with_runner(
        terms: Registry,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
        runner: Box<dyn crate::dial::Runner>,
    ) -> Arc<Shared> {
        let archive = Archive::new(workspaces.path().with_file_name("archive"));
        Self::build(terms, None, build, drop_dir, workspaces, archive, runner)
    }

    fn build(
        terms: Registry,
        control: Option<Box<dyn Control>>,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
        archive: Archive,
        runner: Box<dyn crate::dial::Runner>,
    ) -> Arc<Shared> {
        let secrets = Arc::new(Secrets::new(workspaces.path()));
        let hosts = Hosts::with_runner(runner, secrets.clone());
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
            hosts,
            secrets,
            repos: Arc::new(crate::repo::Repos::new(events.clone())),
            operations: Default::default(),
            awake: Default::default(),
            events,
            last_busy: Mutex::new(Instant::now()),
            started: Instant::now(),
        });
        // 程序结束时归档
        let weak = Arc::downgrade(&shared);
        shared.terms.on_end(Box::new(move |session, code| {
            weak.upgrade()
                .is_some_and(|shared| Archive::ended(&shared, session, code))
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

    /// 常驻进程启动后：读回休眠的终端，补存上次意外退出时在跑的会话（跑着 AI 程序的按休眠留着），
    /// 开始记在跑的。
    pub fn start_archive(self: &Arc<Self>) {
        // 编号接着上次的往下编（休眠的读回来以前设：读回来的编号也往后让）
        (self.terms).set_id_file(crate::dirs::kuai_root().join("term-next"));
        crate::doze::start(self);
        let adopted: Vec<(String, u64)> = self
            .terms
            .all()
            .iter()
            .map(|session| (session.id.clone(), session.created_at()))
            .collect();
        let names = self.terms.names();
        self.archive.recover(
            &adopted,
            |recovered| crate::doze::recovered(self, recovered),
            |term, created| (names.name(term, created), names.made(term, created)),
        );
        self.archive.repair_codex(&crate::archive::codex_home());
        Archive::start(self);
    }

    /// 连着几个客户端。别的电脑的 kuaid 连过来的那条链路自己不算，算它上面开的虚拟连接。
    pub fn clients(&self) -> usize {
        let conns = self.conns.locked();
        (conns.values())
            .filter(|conn| !conn.carrier.load(Ordering::Relaxed))
            .count()
    }

    /// 没有客户端连着、也没有终端会话，已经这样多久了。还有的话是 0。
    pub fn idle_for(&self) -> Duration {
        let mut last_busy = self.last_busy.locked();
        // 有按时运行的任务、干着活的对话会话、开着的端口转发、到别的主机的链路也不算闲着：退出了
        // 就没人按时运行、干活和转发也断了
        if !self.conns.locked().is_empty()
            || self.terms.count() > 0
            || self.tasks.has_scheduled()
            || self.agents.busy()
            || self.forwards.busy()
            || self.hosts.busy()
        {
            *last_busy = Instant::now();
            return Duration::ZERO;
        }
        last_busy.elapsed()
    }

    /// 杀掉所有客户端正在跑的 git（升级换程序前）。
    pub fn kill_git(&self) {
        for conn in self.conns.locked().values() {
            conn.kill_git();
        }
    }

    /// 升级换程序前：在做的 Git 写先做完（最多等 30 秒，联网的到时取消），不再接新的（见
    /// `Operations::drain`）。还没完就报错、照常接，这次不换。
    pub fn drain_writes(&self) -> Result<()> {
        if self.operations.drain(Duration::from_secs(30)) {
            return Ok(());
        }
        self.operations.reopen();
        bail!(tr("无法更新：Git 操作仍在进行"))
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
            #[cfg(windows)]
            logon: crate::logon::status(),
            #[cfg(not(windows))]
            logon: None,
            awake: Some(self.awake.status(!self.workspaces.get().awake_off)),
        }
    }

    /// 名单变了（从 `before` 到 `after`），跟着收拾：照旧设置连着的链路断开；删掉的主机、登录方式
    /// 改了的主机，存着的和输入过的密码、口令不留（旧密码不交给新地址）。
    pub fn follow_servers(&self, before: &Store, after: &Store) {
        if before.servers == after.servers {
            return;
        }
        self.hosts.follow(after);
        // 替别的电脑连着名单里的主机的（转接）也一样
        let conns: Vec<Arc<Conn>> = self.conns.locked().values().cloned().collect();
        for conn in conns {
            conn.relays.follow(after);
        }
        for old in &before.servers {
            let dropped = match after.server(&old.id) {
                None => {
                    self.hosts.forget(&old.id);
                    self.secrets.delete(&old.id)
                }
                Some(new) if !crate::secrets::same_login(old, new) => {
                    self.hosts.forget_stale(new);
                    self.secrets.drop_stale(new)
                }
                Some(_) => continue,
            };
            if let Err(err) = dropped {
                crate::daemon::log(&format!("删不掉主机 {} 存着的密码、口令：{err:#}", old.id));
            }
        }
    }

    /// SSH 主机的密码、口令存在哪（状态文件旁边，见 [`crate::sshx::secrets`]）。
    pub fn ssh_secrets(&self) -> PathBuf {
        crate::sshx::secrets::path(self.workspaces.path())
    }

    /// SSH 页这几台主机的登录变了（地址、用户名、登录方式、私钥，含分组带来的）或者删了：存着的、
    /// 这次连接期间输入过的、客户端带来过的密码和口令都不再交给它们，闲着的文件连接断开。
    pub fn ssh_logins_changed(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        crate::sshx::secrets::prune(&self.ssh_secrets(), &self.workspaces.get(), ids);
        self.ssh_forget_cached(ids);
    }

    /// SSH 页这几台主机：各个客户端连着的期间输入过、带来过的密码和口令不再用。
    pub fn ssh_forget_cached(&self, ids: &[String]) {
        crate::sshx::answers::forget_hosts(ids);
        let conns: Vec<Arc<Conn>> = self.conns.locked().values().cloned().collect();
        for conn in conns {
            conn.sftp.forget_hosts(ids);
        }
    }

    /// 照存着的把端口转发对一遍（见 [`crate::sshx::forward::Forwards::sync`]）。`asker`：新起的要
    /// 密码时问哪个客户端、它带来的密码；没有就不问人（常驻进程启动时、改了设置）。
    pub fn sync_forwards(&self, asker: Option<(&Conn, BTreeMap<String, String>)>) {
        let Ok(helper) = crate::exe() else {
            return;
        };
        let store = self.workspaces.get();
        let mut secrets = crate::sshx::secrets::load(&self.ssh_secrets(), &store);
        let (conn, env, quiet) = match asker {
            Some((conn, carried)) => {
                secrets.extend(carried);
                (conn.id, conn.env(), false)
            }
            None => (0, Vec::new(), true),
        };
        let dial = crate::sshx::sftp::Dial {
            store,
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
            shared.upgrade()?.prompted(tag?, prompt)
        });
        match started {
            Ok(env) => fr_core::git::set_extra_env(env),
            // 开不了也照常工作，只是要密码的操作会直接失败
            Err(err) => crate::daemon::log(&format!("密码转发不可用：{err:#}")),
        }
    }
}

impl Shared {
    /// 带着标记 `tag` 的 git、ssh 问了 `prompt`：怎么答。None 是不答（它的这次认证失败）。
    fn prompted(&self, tag: &str, prompt: &str) -> Option<String> {
        use crate::sshx::answers::{self, Asked, Reply};
        // SSH 会话、连主机、转接的 ssh：存着的密码、口令先答一次，别的问发起的客户端
        let asked = match answers::reply(tag, prompt) {
            Some(Reply::Saved(secret)) => return Some(secret),
            Some(Reply::Refuse) => return None,
            Some(Reply::Ask(asked)) => asked,
            // 客户端自己的标记：它的 git 在问
            None => Asked {
                conn: tag.strip_prefix('c')?.parse().ok()?,
                ..Asked::default()
            },
        };
        // 先放开连接表再问：等人回答的时候别的客户端也在问、在连
        let conn = self.conns.locked().get(&asked.conn).cloned();
        let answer = conn.and_then(|conn| conn.ask(&asked, prompt));
        match &answer {
            Some(answer) => answers::answered(tag, prompt, answer),
            None => answers::declined(tag),
        }
        answer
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
    /// 同一个文件的 `fs.pwrite` 排着队做（见 [`Writes`]）
    writes: Arc<Writes>,
    /// SSH 页「文件」用的 SFTP 连接，断开时跟着结束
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
}

/// 直接连上来的那个进程（Windows 上的本机通道；经转接的是转接程序）。
pub struct Peer {
    /// 它是不是以管理员身份（提权）运行的；要在读到它发的东西以后问
    #[cfg_attr(not(windows), allow(dead_code))]
    pub elevated: Box<dyn Fn() -> bool + Send + Sync>,
    /// 它在桌面会话里（不是经 sshd 来的）：弹得出 UAC
    #[cfg_attr(not(windows), allow(dead_code))]
    pub interactive: bool,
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

/// `term.open` 给了程序和参数（[`TermOpen::argv`]）：按这个终端开的 shell 加引号拼成一行，当作要替
/// 用户输入的命令。拼不了的（见 [`fr_core::task::Shell::argv_line`]）报错，不开终端。
fn argv_launch(mut params: TermOpen) -> Result<TermOpen> {
    if params.argv.is_empty() {
        return Ok(params);
    }
    let shell = crate::tasks::shell_kind(&params.shell);
    let command = shell.argv_line(&params.argv).map_err(|word| {
        ApiError::new(
            ErrorCode::BadRequest,
            tf!(
                "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                word = word
            ),
        )
    })?;
    params.argv.clear();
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
/// 握手的 `client` 是 2.4 以前的 Kuai：不认识 Antigravity（[`Agy`]），会话、归档列表里有一条就
/// 整份读不了，给它的不带这几条。不报名字的（测试、探测工具）不算。
fn before_agy(client: &str) -> bool {
    fr_core::tasks::client_version(client).is_some_and(|version| version < (2, 4, 0))
}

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
        root: running_as_root(),
        shell: default_shell_program(),
    })?)
}

/// 终端默认开的 shell（[`Hello::shell`]）。
fn default_shell_program() -> String {
    #[cfg(windows)]
    return (crate::term::hosted::default_shell().into_iter().next()).unwrap_or_default();
    #[cfg(not(windows))]
    String::new()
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
        if let Some(sock) = self.auth_sock.locked().clone() {
            env.push(("SSH_AUTH_SOCK".into(), sock));
        }
        env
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
            asking: Arc::new(move || !asking.asks.locked().is_empty()),
        }
    }

    /// 问这个客户端要密码，等它回答。`asked` 里是引起这次提问的请求、登录的是哪台主机、是不是
    /// 答错了再问。
    fn ask(&self, asked: &crate::sshx::answers::Asked, prompt: &str) -> Option<String> {
        self.put(Ask {
            server: Some(asked.host.clone()).filter(|host| !host.is_empty()),
            retry: asked.retry,
            ..Ask::new(0, asked.request, prompt)
        })
    }

    /// 把一句话（`ask`，编号由这里编）问这个客户端，等它回答。
    fn put(&self, ask: Ask) -> Option<String> {
        let id = self.next_ask.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.asks.locked().insert(id, tx);
        let ask = Response {
            ask: Some(Ask { id, ..ask }),
            ..Default::default()
        };
        self.out.push(&ask, &[]);
        // 客户端断开时登记的那一头被丢掉，这里马上返回
        let answer = rx.recv_timeout(ASK_TIMEOUT).ok().flatten();
        self.asks.locked().remove(&id);
        answer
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
            next_ask: AtomicU64::new(1),
            auth_sock: link.map_or_else(Arc::default, |link| link.auth_sock.clone()),
            scoped: link.is_some(),
            carrier: AtomicBool::new(false),
            uploads: Mutex::new(Uploads::new(shared.drop_dir.clone())),
            relays: Arc::default(),
            lang: Mutex::default(),
            client: Mutex::default(),
            writes: Arc::default(),
            sftp: Arc::default(),
            hangup,
            via: Mutex::new(Via::No),
            bridged: link.map_or_else(Arc::default, |link| link.bridged.clone()),
            origin: peer
                .clone()
                .or_else(|| link.and_then(|link| link.origin.clone())),
            peer,
        });
        shared.conns.locked().insert(conn.id, conn.clone());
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
        shared.agents.unwatch(self.id, None);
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
    let wire = Wire::new(writer);
    let root = Conn::join_peer(
        shared,
        wire.outbox(protocol::ROOT),
        None,
        Arc::new(hangup),
        peer.map(Arc::new),
    );
    let mut root_watchers = Watchers::new();
    let mut scopes: HashMap<Scope, (Arc<Conn>, Watchers)> = HashMap::new();
    let mut input = BufReader::with_capacity(1 << 16, reader);
    let mut tunnel: Option<Arc<Tunnel>> = None;
    loop {
        let frame = match protocol::read_frame(&mut input) {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(err) => {
                crate::daemon::log(&format!("客户端 {} 发来的消息读不了：{err:#}", root.id));
                break;
            }
        };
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
                crate::daemon::log(&format!("客户端 {} 发来的消息读不了：{err}", root.id));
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

/// 带 `host` 的 `hello`：接通那台主机（没连着就拨，见 [`crate::dial`]），结果是它的握手结果；之后这条
/// 连接上的消息都原样转给它。途中的提问、进度发到这条连接上。要等，在自己的线程里做。
fn connect_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, ask: &HelloAsk) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let store = shared.workspaces.get();
    let known = (store.server(ask.host.trim())).map(|server| server.machine.clone());
    let opened = own_exe().and_then(|exe| {
        let local = Local {
            store,
            build: shared.build.clone(),
            exe,
        };
        let front = Front {
            quiet: ask.quiet,
            bundle: ask.bundle.as_ref(),
            ..conn.front(id, &abort)
        };
        let sink = Arc::new(FrontSink {
            out: conn.out.clone(),
            hangup: conn.hangup.clone(),
            lang: *conn.lang.locked(),
        });
        shared.hosts.open(&front, &local, ask, sink)
    });
    conn.running.locked().remove(&id);
    let tunnel = match opened {
        Ok(tunnel) => tunnel,
        Err(err) => return conn.reply(id, Err(err)),
    };
    let hello = tunnel.hello.clone();
    // 它是哪台电脑，连上了才知道：和名单里记的不一样就记下（别的电脑靠它认出同一台）
    let machine = hello.get("machine").and_then(Value::as_str);
    if let (Some(known), Some(machine)) = (known, machine.filter(|machine| !machine.is_empty()))
        && known.as_deref() != Some(machine)
    {
        let seen = fr_core::store::Op::SeenServer {
            id: ask.host.trim().to_string(),
            machine: machine.to_string(),
        };
        if let Err(err) = shared.workspaces.apply(&[seen]) {
            crate::daemon::log(&format!("记不下主机的标识：{err:#}"));
        }
    }
    {
        // 先接通再回话：客户端收到结果以后发的头一条就要转过去
        let mut via = conn.via.locked();
        match &*via {
            Via::No => *via = Via::Open(Arc::new(tunnel)),
            // 等的时候客户端走了，或者这条连接已经通到一台主机了
            Via::Gone | Via::Open(_) => {
                let again = matches!(&*via, Via::Open(_));
                drop(via);
                tunnel.close();
                if again {
                    conn.reply(id, Err(bad_param("host")));
                }
                return;
            }
        }
    }
    // 这条连接上原来订阅的、接着的终端都放掉：之后只转那台主机的消息
    shared.events.leave(conn.id, None);
    shared.repos.tidy();
    shared.terms.detach(conn.id, None);
    shared.agents.unwatch(conn.id, None);
    conn.reply(id, Ok(hello));
}

/// `host.test`：照给的设置登录一次，回主机的情况（见 [`Hosts::test`]）。途中的提问、进度发到这条连接
/// 上，可以取消。要等，在自己的线程里做。
fn test_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let tested = (|| {
        let test: HostTest = serde_json::from_value(params).map_err(bad)?;
        let local = Local {
            store: shared.workspaces.get(),
            build: shared.build.clone(),
            exe: own_exe()?,
        };
        let front = Front {
            bundle: test.bundle.as_ref(),
            ..conn.front(id, &abort)
        };
        let given = test.secret.as_deref().filter(|secret| !secret.is_empty());
        let secret = (given, test.no_saved);
        let tested = shared.hosts.test(&front, &local, &test.server, secret)?;
        Ok(serde_json::to_value(tested)?)
    })();
    conn.running.locked().remove(&id);
    conn.reply(id, tested);
}

/// `host.forward`：把主机上的端口转到这台电脑上（见 [`Hosts::forward`]），一直开到取消、这条连接断开，
/// 或者 ssh 结束。途中的提问、进度、开起来以后监听的端口发到这条连接上。在自己的线程里做。
fn forward_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let ended = (|| {
        let ask: HostForward = serde_json::from_value(params).map_err(bad)?;
        let local = Local {
            store: shared.workspaces.get(),
            build: shared.build.clone(),
            exe: own_exe()?,
        };
        shared
            .hosts
            .forward(&conn.front(id, &abort), &local, &ask)?;
        Ok(json!({}))
    })();
    conn.running.locked().remove(&id);
    conn.reply(id, ended);
}

/// `scope.open`：在这条链路上开一个虚拟连接。握手和单独连上来的一样（主版本对得上才开）。
fn open_scope(
    shared: &Shared,
    root: &Conn,
    wire: &Wire,
    scopes: &mut HashMap<Scope, (Arc<Conn>, Watchers)>,
    params: Value,
) -> Result<Value> {
    let open: ScopeOpen = serde_json::from_value(params).map_err(bad)?;
    if open.scope == protocol::ROOT || scopes.contains_key(&open.scope) {
        bail!(bad_param("scope"));
    }
    let lang = Lang::parse(&open.lang);
    let _lang = fr_core::i18n::scoped(lang);
    let greeted = hello(
        shared,
        &HelloAsk {
            api: open.api,
            client: open.client.clone(),
            ..Default::default()
        },
    )?;
    let conn = Conn::join(shared, wire.outbox(open.scope), Some(root), Arc::new(|| {}));
    *conn.lang.locked() = lang;
    shared.events.set_legacy(conn.id, before_agy(&open.client));
    *conn.client.locked() = open.client;
    root.carrier.store(true, Ordering::Relaxed);
    scopes.insert(open.scope, (conn, Watchers::new()));
    Ok(greeted)
}

/// `events.subscribe`：各主题推快照（或者补发 `since` 以后的改动），之后推改动，直到取消或断开。
fn subscribe(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) -> Result<()> {
    let mut ask: Subscribe = serde_json::from_value(params).map_err(bad)?;
    ask.topics.sort();
    ask.topics.dedup();
    if ask.topics.is_empty() {
        bail!(bad_param("topics"));
    }
    if ask.topics.contains(&Topic::Repo) {
        // 一个订阅只订一个仓库，不和别的主题混
        let (true, Some(path)) = (ask.topics.len() == 1, ask.repo) else {
            bail!(bad_param("repo"));
        };
        subscribe_repo(shared, conn, id, path, ask.summary);
        return Ok(());
    }
    let (events, out) = (&shared.events, &conn.out);
    for topic in ask.topics {
        let since = ask.since.get(&topic).copied();
        match topic {
            Topic::State => shared.workspaces.join(events, conn.id, id, out, since),
            Topic::Tasks => shared.tasks.join(events, conn.id, id, out, since),
            Topic::Archives => shared.archive.join(events, conn.id, id, out, since),
            Topic::Sessions => shared.terms.join(events, conn.id, id, out, since),
            Topic::Repo => unreachable!(),
        }
    }
    Ok(())
}

/// `operation.wait`（写的请求也是）：一个流，变了推一块（最快 0.2 秒一块），做完了马上以最后的样子
/// 结束。`cancel` 只是不等了，操作照做。
fn wait_operation(conn: &Arc<Conn>, id: u64, op: Arc<crate::operation::Op>) {
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let conn = conn.clone();
    std::thread::spawn(move || {
        let mut seen = 0;
        loop {
            let (now, version) = op.wait(seen, Duration::from_millis(500));
            if flag.load(Ordering::Relaxed) {
                break;
            }
            if now.done {
                conn.running.locked().remove(&id);
                return conn.reply(id, serde_json::to_value(now).map_err(Into::into));
            }
            if version > seen {
                seen = version;
                let chunk = Response {
                    id,
                    chunk: true,
                    result: serde_json::to_value(now).ok(),
                    ..Default::default()
                };
                conn.out.push_latest(id, &chunk, &[]);
                op.wait_done(Duration::from_millis(200));
            }
        }
        conn.running.locked().remove(&id);
    });
}

/// 仓库的读请求：都要跑 git、可能等 git，在自己的线程里做；`cancel` 停下等的。
fn repo_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request, payload: Vec<u8>) {
    let id = request.id;
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let (repos, conn) = (shared.repos.clone(), conn.clone());
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        let result = repos.handle(&request.method, request.params, payload, &flag);
        conn.running.locked().remove(&id);
        match result {
            Ok((result, payload)) => {
                let response = Response {
                    id,
                    result: Some(result),
                    bytes: payload.len() as u64,
                    ..Default::default()
                };
                conn.send(&response, &payload);
            }
            Err(err) => conn.reply(id, Err(err)),
        }
    });
}

/// 订阅一个仓库：在自己的线程里读第一遍（不挡这条连接上的别的请求），读完再登记，第一条就是
/// 读到的快照。读的时候取消了就不登记。
fn subscribe_repo(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, path: String, summary: bool) {
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        let opened = shared.repos.open(&path);
        // 持着这把锁登记：取消要么在这之前（看到标记），要么在这之后（退订掉刚登记的）
        let mut running = conn.running.locked();
        running.remove(&id);
        if flag.load(Ordering::Relaxed) {
            drop(running);
            // 先放掉手上的：收拾时还被人拿着的不收（见 `Repos::tidy`）
            drop(opened);
            shared.repos.tidy();
            return;
        }
        match opened {
            Ok(model) => model.join(&shared.events, conn.id, id, &conn.out, summary),
            Err(err) => {
                drop(running);
                conn.reply(id, Err(err));
            }
        }
    });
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
        // 归档条目存成了才结束会话；存不成时会话照旧在线
        let saved = (shared.agents).archive(id, |info| shared.archive.save_agent(info, name))?;
        return match saved {
            Some(info) => Ok(serde_json::to_value(info)?),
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
    watchers: &mut Watchers,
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
                if let Some(running) = conn.running.locked().get(&target).cloned() {
                    running.stop();
                }
                watchers.remove(&target);
                shared.events.leave(conn.id, Some(target));
                shared.repos.tidy();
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
        method if m::REPO_READS.contains(&method) => repo_request(shared, conn, request, payload),
        method if fr_core::write::METHODS.contains(&method) => {
            let ask = match fr_core::write::WriteAsk::parse(method, request.params, payload) {
                Some(Ok(ask)) => ask,
                Some(Err(err)) => return conn.reply(id, Err(bad(err))),
                None => return conn.reply(id, Err(bad_param("method"))),
            };
            // 移除工作树（Git 页）：同会话页的「移除」（`worktree.remove`），还有会话开在里面就不删。
            // 原来只看 Git 页自己进过的那一层，会话页、别的窗口开在里面的会话照删
            if let fr_core::write::Write::WorktreeDelete(remove) = &ask.write
                && worktree_busy(shared, &remove.path)
            {
                let busy = ApiError::new(ErrorCode::Conflict, tr("此工作树中仍有会话，请先结束"));
                return conn.reply(id, Err(anyhow::anyhow!(busy)));
            }
            let op = shared
                .operations
                .start(method, std::slice::from_ref(&ask.repo));
            shared.repos.write(op.clone(), ask, conn.env());
            wait_operation(conn, id, op);
        }
        m::REPO_CLONE => {
            let ask: fr_core::write::CloneAsk = match serde_json::from_value(request.params) {
                Ok(ask) => ask,
                Err(err) => return conn.reply(id, Err(bad(err))),
            };
            let target = format!("{}/{}", ask.parent.trim_end_matches(['/', '\\']), ask.name);
            let op = shared.operations.start(m::REPO_CLONE, &[target]);
            shared.repos.clone_repo(op.clone(), ask, conn.env());
            wait_operation(conn, id, op);
        }
        m::REPO_FETCH | m::REPO_PULL => {
            let ask: fr_core::operation::RemoteAsk =
                match serde_json::from_value(request.params).map_err(bad) {
                    Ok(ask) => ask,
                    Err(err) => return conn.reply(id, Err(err)),
                };
            if ask.repos.is_empty() {
                return conn.reply(id, Err(bad_param("repos")));
            }
            let op = shared.operations.start(&request.method, &ask.repos);
            let pull = request.method == m::REPO_PULL;
            shared.repos.remote(op.clone(), pull, ask.prune, conn.env());
            conn.reply(
                id,
                serde_json::to_value(op.snapshot().0).map_err(Into::into),
            );
        }
        m::OPERATION_GET | m::OPERATION_CANCEL => {
            let found =
                (param("id").and_then(Value::as_str)).and_then(|op| shared.operations.get(op));
            let Some(op) = found else {
                return conn.reply(id, Err(gone(tr("操作不存在或已过期"))));
            };
            if request.method == m::OPERATION_CANCEL {
                op.cancel();
            }
            conn.reply(
                id,
                serde_json::to_value(op.snapshot().0).map_err(Into::into),
            );
        }
        m::OPERATION_WAIT => {
            let found =
                (param("id").and_then(Value::as_str)).and_then(|op| shared.operations.get(op));
            let Some(op) = found else {
                return conn.reply(id, Err(gone(tr("操作不存在或已过期"))));
            };
            wait_operation(conn, id, op);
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
                // 为它新建的工作树照仓库的设置处理：删了的「继续」时照分支建回来
                spawn(move || {
                    let made = made_of(&shared, &session);
                    conn.reply(id, archive_session(&shared, &session, &name));
                    worktree_after(&shared, made);
                });
            }
        },
        "relay.open" => {
            let opened = serde_json::from_value::<RelayOpen>(request.params)
                .map_err(bad)
                .and_then(|params| {
                    let helper = own_exe()?;
                    let store = shared.workspaces.get();
                    let env = conn.env();
                    let asker = crate::sshx::login::Asker {
                        conn: conn.id,
                        request: id,
                        env: &env,
                        helper: &helper,
                        quiet: params.quiet,
                    };
                    let secret_of = |host: &str| {
                        let server = store.server(host)?;
                        (shared.hosts.secret(server))
                            .filter(|_| !(params.plain && !server.password_auth))
                    };
                    let server = (params.server.as_str(), params.command.as_str());
                    let askpass = shared.hosts.askpass_env();
                    let (cmd, tags, way) =
                        crate::relay::command(&store, &secret_of, server, &asker, &askpass)?;
                    // 用知道的私钥口令只试公钥认证的（被拒绝时告诉客户端，它不带口令再来一次）
                    let keyed = {
                        let (target, route) = way.nodes();
                        (route.iter().chain([target]))
                            .any(|node| !node.password_auth && secret_of(&node.id).is_some())
                    };
                    // 标记在转接结束、起不来时撤掉
                    let tags = crate::dial::Tags(tags);
                    let pipes = shared.hosts.spawn(cmd)?;
                    // 客户端答的密码、口令登录上了就记着：它这次连接后面的 ssh、之后重连不用再问
                    let hosts = shared.hosts.clone();
                    conn.relays.open(
                        id,
                        (pipes, way, keyed),
                        &conn.out,
                        move |login| match login {
                            Login::Passed => hosts.remember(&store, &tags.0),
                            Login::Denied => hosts.distrust(&tags.0, |_| false),
                        },
                    );
                    Ok(())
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
            let client = conn.client.locked().clone();
            let applied = serde_json::from_value::<TaskApply>(request.params)
                .map_err(bad)
                .and_then(|params| shared.tasks.apply_from(params.ops, &client))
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
        // 给 AI 程序的 kuai 技能：从预设推目录在 Linux 上要问登录 shell 的环境变量，放到自己的线程里
        method if method.starts_with("skill.") => {
            let store = shared.workspaces.get();
            let conn = conn.clone();
            spawn(move || conn.reply(id, crate::skill::request(&store, &request)));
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
        // 添加手机（见 `pair`）：读写 authorized_keys、试连、等提权的进程代写，放到自己的线程里；
        // 客户端取消、断开了不等
        m::PAIR_CHECK
        | m::PAIR_START
        | m::PAIR_LIST
        | m::PAIR_ANSWER
        | m::PAIR_CANCEL
        | m::PAIR_PROBE
        | m::PAIR_WAIT
        | m::PHONE_LIST
        | m::PHONE_REMOVE => {
            let (method, params, conn) = (request.method.clone(), request.params, conn.clone());
            let origin = conn.pair_origin();
            let stop = Arc::new(AtomicBool::new(false));
            (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
            spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                let result = crate::pair::request(&method, params, origin, &stopped);
                conn.running.locked().remove(&id);
                if !stopped() {
                    conn.reply(id, result);
                }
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
                    let made = made_of(&shared, &term);
                    if fr_core::agent::is_agent_id(&term) {
                        let closed = shared.agents.get(&term).is_some();
                        shared.agents.close(&term, false);
                        conn.reply(id, Ok(json!({ "closed": closed })));
                    } else {
                        let closed =
                            shared.tasks.close_term(&shared, &term) || shared.terms.close(&term);
                        shared.archive.forget_live(&term);
                        conn.reply(id, Ok(json!({ "closed": closed })));
                    }
                    worktree_after(&shared, made);
                });
            }
        },
        // 要运行几家的程序、上 npm 查：放到自己的线程里
        m::PROGRAMS_STATUS => {
            let ask = serde_json::from_value::<fr_core::programs::ProgramsAsk>(request.params)
                .unwrap_or_default();
            let conn = conn.clone();
            spawn(move || {
                let status = crate::programs::status(ask.refresh);
                conn.reply(id, Ok(serde_json::to_value(status).unwrap_or_default()));
            });
        }
        m::WORKTREE_STATUS | m::WORKTREE_REMOVE | m::WORKTREE_LIST => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (request.method.clone(), request.params);
            spawn(move || conn.reply(id, worktree_request(&shared, &method, params)));
        }
        // 不再等代理：终端里的命令不输入；对话会话不启动程序，排着的话还给客户端（放回输入框）
        m::SESSION_CANCEL_LAUNCH => {
            let cancelled = required(&request.params, "id").and_then(|session| {
                if fr_core::agent::is_agent_id(&session) {
                    // `images`：附的图（旧客户端不认，只放回文字）
                    let held = shared.agents.cancel_wait(&session)?;
                    let images: Vec<_> = held.iter().flat_map(|(_, images)| images).collect();
                    let texts: Vec<_> = held.iter().map(|(text, _)| text).collect();
                    return Ok(json!({ "texts": texts, "images": images }));
                }
                let term = shared
                    .terms
                    .get(&session)
                    .ok_or_else(|| gone(tr("终端已结束")))?;
                if !term.cancel_launch() {
                    bail!(ApiError::new(ErrorCode::Conflict, tr("未在等待代理")));
                }
                // 命令不输入了：不再算从预设开的（列表里不叫预设的名字，重启也不再输入）
                shared.terms.set(&session, None, Some(None), None)?;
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
            let mut items = shared.terms.sessions();
            if before_agy(&conn.client.locked()) {
                items.retain(|info| (info.agent.as_ref()).is_none_or(|brief| brief.agent != Agy));
            }
            conn.reply(id, Ok(json!({ "items": items })));
        }
        m::ARCHIVE_LIST => {
            let mut items = shared.archive.list();
            if before_agy(&conn.client.locked()) {
                items.retain(|info| info.agent != Some(Agy));
            }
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
                let no_sleep = match param("no_sleep") {
                    None => None,
                    Some(value) => Some(value.as_bool().ok_or_else(|| bad_param("no_sleep"))?),
                };
                shared.terms.set(&wanted, name, start, no_sleep)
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
        // SSH 页的主机当手机的跳板机：要等登录，同上
        m::SSH_PAIR_CHECK
        | m::SSH_PAIR_START
        | m::SSH_PAIR_ALLOW
        | m::SSH_PAIR_CANCEL
        | m::SSH_PAIR_PROBE
        | m::SSH_PHONE_LIST
        | m::SSH_PHONE_REMOVE => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, ssh_pair_request(&shared, &conn, request)));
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
                    let (before, store) = shared.workspaces.apply_seen(&params.ops, params.rev)?;
                    shared.follow_servers(&before, &store);
                    // SSH 页的主机删了、登录变了（含分组带来的用户名、私钥）：密码、口令不再交给它
                    shared.ssh_logins_changed(&crate::sshx::changed_logins(&before, &store));
                    // 删了的主机：开着的 SSH 会话一起结束（桌面端、命令行删的都一样）
                    let removed: Vec<String> = (before.hosts.iter())
                        .filter(|host| store.host(&host.id).is_none())
                        .map(|host| host.id.clone())
                        .collect();
                    if !removed.is_empty() {
                        shared.terms.close_ssh_hosts(&removed);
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
                    // 不睡眠的开关改了：马上照新的挡或放开
                    if params
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::SetAwake { .. }))
                    {
                        crate::awake::Awake::nudge(shared);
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
                .and_then(|ask| conn.asks.locked().remove(&ask));
            if let Some(waiter) = waiter {
                let answer = param("answer").and_then(Value::as_str).map(str::to_string);
                let _ = waiter.send(answer);
            }
        }
        m::BRIDGE_AGENT | legacy::BRIDGE => {
            conn.bridged.store(true, Ordering::Relaxed);
            let reported = param("auth_sock")
                .and_then(Value::as_str)
                .map(str::to_string);
            // 固定地址马上改指到这条连接转发来的：按编号接回的旧终端（term_attach 不经 term_env）
            // 里的 shell 用的也是固定地址，原来要等下次新开终端才改指，期间指着断掉的连接
            if let (Some(control), Some(sock)) = (&shared.control, &reported) {
                control.auth_sock(sock);
            }
            *conn.auth_sock.locked() = reported;
        }
        "term.open" => {
            let params = serde_json::from_value::<TermOpen>(request.params)
                .map_err(bad)
                .and_then(argv_launch);
            // 新开、建回工作树要一会儿（先获取远程的更久）：放到自己的线程里
            if let Ok(params) = &params
                && (params.worktree.is_some() || params.made.is_some())
            {
                let (conn, shared, params) = (conn.clone(), shared.clone(), params.clone());
                spawn(move || {
                    if let Err(err) = term_open_worktree(&shared, &conn, id, params) {
                        conn.reply(id, Err(err));
                    }
                });
                return;
            }
            let opened = params.and_then(|mut params| {
                repo_vars_launch(&mut params, &shared.workspaces.get())?;
                let mut env = term_env(shared, conn);
                if let Some(first) = &params.launch {
                    env.push((fr_core::task::PROMPT_ENV.to_string(), first.prompt.clone()));
                }
                let created = shared
                    .terms
                    .open(&params, env, conn.caller(id), &conn.out)?;
                // 归档的「继续」：接上了再删归档
                if let (Some(session), Some(archive)) = (&created, &params.archive) {
                    shared.archive.continue_from(session, archive);
                }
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
        m::TERM_WAKE => {
            let woke = required(&request.params, "id").and_then(|term| {
                let session = shared
                    .terms
                    .get(&term)
                    .ok_or_else(|| gone(tr("会话已结束")))?;
                session.wake_up();
                Ok(json!({}))
            });
            conn.reply(id, woke);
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
                .and_then(|params| conn.uploads.locked().put(params, &payload))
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
            let job = move || {
                let done = {
                    let _lang = fr_core::i18n::scoped(Some(lang));
                    fs_request(request, &payload)
                };
                match done {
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
            *conn.lang.locked() = lang;
            shared.events.set_legacy(conn.id, before_agy(&ask.client));
            *conn.client.locked() = ask.client.clone();
            // 握手时说的语言马上就用：版本对不上的错误也照它的语言写
            let _lang = fr_core::i18n::scoped(lang);
            if ask.host.is_empty() {
                conn.reply(id, hello(shared, &ask));
            } else if conn.scoped {
                // 别的电脑的 kuaid 经这台去连再往后一台，走的是转接（`relay.open`），不在虚拟连接里套
                let nested =
                    ApiError::new(ErrorCode::Unsupported, tr("无法经此连接再连接其他主机"));
                conn.reply(id, Err(nested.into()));
            } else {
                let (shared, conn) = (shared.clone(), conn.clone());
                spawn(move || connect_host(&shared, &conn, id, &ask));
            }
        }
        m::HOST_TEST => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || test_host(&shared, &conn, id, request.params));
        }
        m::HOST_FORWARD => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || forward_host(&shared, &conn, id, request.params));
        }
        legacy::INFO => legacy::info(shared, conn, id),
        // 带着代理的状态：要连一下代理（连不上的等到超时），不卡住这条连接
        m::DAEMON_STATUS | m::AUTOSTART_SET => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, simple(&shared, &request)));
        }
        #[cfg(windows)]
        m::DAEMON_LOGON
        | m::DAEMON_LOGON_TAKE
        | m::DAEMON_LOGON_DONE
        | m::DAEMON_LOGON_WAIT
        | m::DAEMON_KEYS_TAKE
        | m::DAEMON_KEYS_DONE => logon_request(shared, conn, request),
        _ => conn.reply(id, simple(shared, &request)),
    }
}

/// `daemon.logon*`：保存 Windows 密码；`daemon.keys.*`：代写公钥（见 `logon`）。要等的（注册、交给提权的进程办、等活）都在
/// 自己的线程里，客户端断开、取消时不等了。
#[cfg(windows)]
fn logon_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    use fr_core::protocol::{LogonAsk, LogonDone, LogonReply, LogonTake, LogonWait};
    let id = request.id;
    let stop = Arc::new(AtomicBool::new(false));
    (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    spawn(move || {
        let stopped = || stop.load(Ordering::Relaxed);
        let from = conn.requester();
        let params = request.params;
        let result: Result<Value> = (|| match request.method.as_str() {
            m::DAEMON_LOGON => {
                let ask: LogonAsk = serde_json::from_value(params).map_err(bad)?;
                let reply = match crate::logon::set(&ask, &from, &stopped)? {
                    crate::logon::Outcome::Done => LogonReply {
                        status: Some(shared.status()),
                        elevate: None,
                    },
                    crate::logon::Outcome::Elevate(elevate) => LogonReply {
                        status: None,
                        elevate: Some(elevate),
                    },
                };
                Ok(serde_json::to_value(reply)?)
            }
            m::DAEMON_LOGON_TAKE => {
                let ask: LogonTake = serde_json::from_value(params).map_err(bad)?;
                // 等活的转接程序不算客户端
                if ask.token.is_none() {
                    conn.carrier.store(true, Ordering::Relaxed);
                }
                crate::logon::take(&ask, &from, &stopped)
            }
            m::DAEMON_LOGON_DONE => {
                let ask: LogonDone = serde_json::from_value(params).map_err(bad)?;
                crate::logon::done(&ask, &from)?;
                Ok(json!({}))
            }
            // 代写 administrators_authorized_keys（添加手机，见 `pair`）
            m::DAEMON_KEYS_TAKE => {
                let ask: LogonTake = serde_json::from_value(params).map_err(bad)?;
                if ask.token.is_none() {
                    conn.carrier.store(true, Ordering::Relaxed);
                }
                crate::logon::keys_take(&ask, &from, &stopped)
            }
            m::DAEMON_KEYS_DONE => {
                let report = serde_json::from_value(params).map_err(bad)?;
                crate::logon::keys_done(report, &from)?;
                Ok(json!({}))
            }
            _ => {
                let ask: LogonWait = serde_json::from_value(params).map_err(bad)?;
                crate::logon::wait(&ask, &stopped)?;
                Ok(serde_json::to_value(shared.status())?)
            }
        })();
        conn.running.locked().remove(&id);
        // 客户端取消、断开了：不回
        if !stopped() {
            conn.reply(id, result);
        }
    });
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
            // 请求里带的优先（这次连接期间输入的），没带的用这台电脑存的
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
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
    // 屏幕上有了字、又停了一会儿：提示符出来了。等不到（10 秒）也照样输入。等的时候用户自己敲了键
    // 就不替他输入（同新建会话的预设，见 `Session::wait_launch`）：命令会拼进他打了一半的那一行
    let keys = session.keystrokes();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && session.is_alive() {
        let settled = session
            .glance()
            .quiet
            .is_some_and(|quiet| quiet >= Duration::from_millis(400));
        if settled || session.keystrokes() != keys {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if session.keystrokes() != keys {
        crate::daemon::log(&format!("{host}：连接后用户已开始输入，不再运行连接后命令"));
        return;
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
        (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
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
        conn.running.locked().remove(&id);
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
        // 密码一台一台存：存不了的接着存别的，一起报出来（主机已经加上了，之后可以补存）
        for (host, secret) in &plan.secrets {
            let saved =
                crate::sshx::secrets::set(&shared.ssh_secrets(), &after, &host.id, Some(secret));
            if let Err(err) = saved {
                done.unsaved.push(host.name.clone());
                done.unsaved_error = Some(format!("{err:#}"));
            }
        }
        // 导入前就有的不算这次导入的
        let before: Vec<bool> = items.iter().map(|item| item.exists).collect();
        ssh_import::settle(&mut items, &after.hosts);
        for (item, was) in items.iter_mut().zip(before) {
            item.imported = item.exists && !was;
        }
    }
    for item in &mut items {
        item.password = None;
    }
    done.items = items;
    Ok(serde_json::to_value(done)?)
}

/// `host.secret.*`：名单里的主机存着的密码、口令。只能存、删、问有没有，取只给拨号用。结果都是它
/// 现在的情况。
fn host_secret(shared: &Shared, request: &Request) -> Result<Value> {
    let id = required(&request.params, "host")?;
    let store = shared.workspaces.get();
    let server = (store.server(&id)).ok_or_else(|| gone(&tf!("未找到主机 {id}", id = id)))?;
    match request.method.as_str() {
        m::HOST_SECRET_SET => {
            let set: HostSecretSet = serde_json::from_value(request.params.clone()).map_err(bad)?;
            if set.secret.is_empty() {
                bail!(bad_param("secret"));
            }
            // 填的时候是密码还是口令：主机的登录方式在别处改过了就不存，不把密码存成口令
            let kind = match server.password_auth {
                true => SecretKind::Password,
                false => SecretKind::Passphrase,
            };
            if set.kind.is_some_and(|given| given != kind) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("主机的登录方式已更改。请重新填写。")
                ));
            }
            // 填的时候是给哪个地址、私钥文件的：输入以后别处改过就不存（旧地址的密码不交给新地址）
            let now = crate::secrets::binding_of(server);
            if set.binding.as_ref().is_some_and(|given| *given != now) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("主机的地址或登录方式已更改。请重新填写。")
                ));
            }
            match set.keep_usable {
                true => drop(shared.secrets.set_unless_usable(server, &set.secret)?),
                false => shared.secrets.set(server, &set.secret)?,
            }
            // 存了新的：这次运行里输入过的那个不再排在它前面
            shared.hosts.forget(&id);
        }
        m::HOST_SECRET_DELETE => {
            shared.secrets.delete(&id)?;
            shared.hosts.forget(&id);
        }
        _ => {}
    }
    let status = shared.secrets.status(server);
    Ok(serde_json::to_value(HostSecret { status })?)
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
            let store = shared.workspaces.get();
            let hosts = crate::sshx::secrets::set(&shared.ssh_secrets(), &store, host, secret)?;
            // 存了新的、清除了：这次连接期间输入过的、客户端带来过的不再用
            shared.ssh_forget_cached(&[host.to_string()]);
            Ok(json!({ "items": hosts }))
        }
        m::SSH_SECRET_LIST => {
            let store = shared.workspaces.get();
            let saved = crate::sshx::secrets::saved(&shared.ssh_secrets(), &store);
            Ok(json!({ "items": saved }))
        }
        m::HOST_SECRET_SET | m::HOST_SECRET_DELETE | m::HOST_SECRET_STATUS => {
            host_secret(shared, request)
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
        m::TERM_HOOK => {
            let hook: fr_core::protocol::TermHook =
                serde_json::from_value(request.params.clone()).map_err(bad)?;
            if let Some(session) = shared.terms.get(&hook.term) {
                session.hook(&hook.program, hook.event);
            }
            Ok(json!({}))
        }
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
        "chat.unqueue" => conn.reply(
            id,
            agents
                .unqueue(&text("id"), &text("queued"))
                .map(|(text, images)| json!({ "text": text, "images": images })),
        ),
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
                        .and_then(|open| {
                            // 新开工作树、继续归档的（工作树删了要建回来）：照那个仓库的设置
                            let store = shared.workspaces.get();
                            let setup = match (&open.worktree, open.archive.is_empty()) {
                                (Some(_), _) => Some(store.worktree_of(&open.cwd, cfg!(windows))),
                                (None, false) => (shared.archive.agent_entry(&open.archive).ok())
                                    .and_then(|info| info.made)
                                    .map(|made| store.worktree_of(&made.repo, cfg!(windows))),
                                (None, true) => None,
                            };
                            agents.open_with(
                                open,
                                setup,
                                Some(&shared.archive),
                                &conn.env(),
                                Some(&shared.repos),
                            )
                        })
                        .and_then(|id| Ok(serde_json::to_value(agent::Opened { id })?)),
                    "chat.send" => serde_json::from_value::<agent::Send>(params)
                        .map_err(bad)
                        .and_then(|send| agents.send(send))
                        .and_then(|id| Ok(serde_json::to_value(agent::Sent { id })?)),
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
            // 监听在打开它的电脑上的：那边的 Kuai 开着两段才算转发，这台开不了
            if forward.client && request.method == m::SSH_FORWARD_START {
                return Err(ApiError::new(
                    ErrorCode::BadRequest,
                    tr("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始"),
                )
                .into());
            }
            forward.on = request.method == m::SSH_FORWARD_START;
            let store = shared.workspaces.apply(&[Op::PutForward { forward }])?;
            // 上次没连上的不留着：重新起，要密码时问这个客户端
            shared.forwards.forget(&ask.id);
            shared.sync_forwards(Some((conn, ask.secrets)));
            Ok(serde_json::to_value(store)?)
        }
        "ssh.forward.open" => {
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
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
            let spawned = |killer| drop(conn.running.locked().insert(id, Stop::Kill(killer)));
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
            conn.running.locked().remove(&id);
            ended.map(|()| json!({}))
        }
        other => Err(unknown(other)),
    }
}

/// 主机的负载（见 [`crate::sshx::load`]）：每一轮回一份，ssh 结束了才算完。
fn ssh_load_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) -> Result<Value> {
    let id = request.id;
    let ask: fr_core::protocol::SshLoadAsk = serde_json::from_value(request.params).map_err(bad)?;
    let store = shared.workspaces.get();
    let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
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
    let spawned = |killer| drop(conn.running.locked().insert(id, Stop::Kill(killer)));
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
    conn.running.locked().remove(&id);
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
    // 新建、导入的：实际存下的名字（导入重名的在后面加了序号）
    let saved = match request.method.as_str() {
        "ssh.key.list" => None,
        "ssh.key.create" => {
            keys::generate(&dir, &ask.name, &ask.kind, &ask.passphrase)?;
            Some(ask.name.clone())
        }
        "ssh.key.import" => Some(keys::import(&dir, &ask.name, payload, &ask.public)?),
        "ssh.key.install" => {
            let store = shared.workspaces.get();
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
            secrets.extend(ask.secrets);
            let dial = crate::sshx::sftp::Dial {
                store,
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
    };
    let mut reply = json!({ "items": keys::list(&dir) });
    if let Some(name) = saved {
        reply["name"] = name.into();
    }
    Ok(reply)
}

/// SSH 页的主机当手机的跳板机（见 [`crate::sshx::phone`]）。
fn ssh_pair_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) -> Result<Value> {
    let ask: fr_core::pair::SshJump = serde_json::from_value(request.params).map_err(bad)?;
    let store = shared.workspaces.get();
    let secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
    let dial = crate::sshx::sftp::Dial {
        store,
        secrets,
        conn: conn.id,
        env: conn.env(),
        helper: own_exe()?,
        run: shared.ssh_run_dir(),
    };
    crate::sshx::phone::request(&dial, &request.method, ask)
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
    // 这台电脑存着的密码，加上客户端带来的（这次连接期间输入的）
    let dial = |carried| {
        let store = shared.workspaces.get();
        let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
        secrets.extend(conn.sftp.remember(carried));
        Ok::<_, anyhow::Error>(sftp::Dial {
            store,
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
        // `mode`：建的时候就按它定权限（能力 `fs_mode`）
        "fs.mkdir" => files::make_dir_mode(repo, path, number("mode").map(|mode| mode as u32))
            .and_then(|()| done(json!({}))),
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
        // `id`：只写身份是它的那个文件，路径上已换成别的就拒绝（映射盘上开着旧文件的程序）
        "fs.pwrite" if flag("append") => {
            let id = number("id").unwrap_or(0);
            done(serde_json::to_value(files::append(
                repo, path, payload, id,
            )?)?)
        }
        "fs.pwrite" => {
            let (offset, id) = (number("offset").unwrap_or(0), number("id").unwrap_or(0));
            let stat = files::write_at(repo, path, offset, payload, flag("create"), id)?;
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
            done(serde_json::to_value(files::resize_mode(
                repo,
                path,
                size,
                flag("new"),
                number("mode").map(|mode| mode as u32),
                number("id").unwrap_or(0),
            )?)?)
        }
        "fs.touch" => {
            let mtime = number("mtime").ok_or_else(|| bad_param("mtime"))?;
            done(serde_json::to_value(files::set_mtime(repo, path, mtime)?)?)
        }
        "fs.space" => done(serde_json::to_value(files::space(repo)?)?),
        other => Err(unknown(other)),
    }
}

fn term_params(request: &Request) -> Result<TermParams> {
    serde_json::from_value(request.params.clone()).map_err(bad)
}

/// 终端里的 shell 多带的环境变量：这条连接转发了 ssh-agent 的话，给它一个不随连接变的地址。
/// 会话 `id` 为它新建的工作树（[`fr_core::protocol::TermInfo::made`]）。
fn made_of(shared: &Shared, id: &str) -> Option<fr_core::worktree::Made> {
    (shared.terms.sessions().into_iter())
        .find(|info| info.term == id)
        .and_then(|info| info.made)
}

/// 还有会话开在工作树 `path` 里：别动它。
fn worktree_busy(shared: &Shared, path: &str) -> bool {
    (shared.terms.sessions().iter()).any(|info| fr_core::worktree::inside(&info.cwd, path))
}

/// 会话结束了：为它新建的工作树按仓库的设置处理（见 [`crate::worktree::after_end`]）。
fn worktree_after(shared: &Shared, made: Option<fr_core::worktree::Made>) {
    if let Some(made) = made {
        let busy = worktree_busy(shared, &made.path);
        crate::worktree::after_end(&shared.workspaces.get(), &made, busy);
    }
}

/// `worktree.*`（见 `crate::worktree`）：要跑 git，在自己的线程里。
fn worktree_request(shared: &Shared, method: &str, params: Value) -> Result<Value> {
    match method {
        m::WORKTREE_STATUS => {
            let made: fr_core::worktree::Made = serde_json::from_value(params).map_err(bad)?;
            Ok(serde_json::to_value(crate::worktree::status(&made)?)?)
        }
        m::WORKTREE_REMOVE => {
            let path = required(&params, "path")?;
            // 没给仓库（命令行只给目录）：问 git 它的主工作树
            let repo = match required(&params, "repo") {
                Ok(repo) => repo,
                Err(_) => crate::worktree::main_of(&path)?,
            };
            if worktree_busy(shared, &path) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("此工作树中仍有会话，请先结束")
                ));
            }
            crate::worktree::remove_keep_branch(&repo, &path)?;
            Ok(json!({}))
        }
        _ => {
            let repo = required(&params, "repo")?;
            Ok(json!({ "items": crate::worktree::list(&repo)? }))
        }
    }
}

/// `term.open` 带 `worktree`（按仓库的设置新开工作树、拷文件，见 `crate::worktree`）或 `made`（继续
/// 归档的会话：工作树删了照分支建回来），终端开在里面；建了的、仓库设了准备命令的先输入它，运行完再
/// 输入要运行的命令。
fn term_open_worktree(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    id: u64,
    mut params: TermOpen,
) -> Result<()> {
    let (new, old) = (params.worktree.take(), params.made.take());
    // 同名的会话已经有了（连着点了两次）：只接上，不再建工作树
    if (shared.terms.keys()).contains(&crate::term::session_key(&params.key)) {
        let env = term_env(shared, conn);
        (shared.terms).open_made(&params, None, env, conn.caller(id), &conn.out)?;
        return Ok(());
    }
    let store = shared.workspaces.get();
    // 第三项：刚建的（开不成要删）；第四项：要运行准备命令（刚建的、建回来的）
    let (made, setup, fresh, prep) = match (new, old) {
        (Some(new), _) => {
            let setup = store.worktree_of(&params.cwd, cfg!(windows));
            // 和 Git 页的写一样：用这个客户端的 git 环境获取，在仓库的写锁里建
            let (made, failed) = (shared.repos).with_write_lock(Path::new(&params.cwd), || {
                crate::worktree::for_session(&params.cwd, &new, &setup, &conn.env())
            })?;
            log_failed(&made, &failed);
            (made, setup, true, true)
        }
        (None, Some(old)) => {
            let setup = store.worktree_of(&old.repo, cfg!(windows));
            let (failed, again) = crate::worktree::restore(&old, &setup)?;
            log_failed(&old, &failed);
            (old, setup, false, again)
        }
        (None, None) => unreachable!("只有带 worktree、made 的才到这里"),
    };
    params.cwd = made.path.clone();
    let mut env = term_env(shared, conn);
    if let Some(first) = &params.launch {
        env.push((fr_core::task::PROMPT_ENV.to_string(), first.prompt.clone()));
    }
    let opened = repo_vars_launch(&mut params, &shared.workspaces.get()).and_then(|()| {
        (shared.terms).open_made(&params, Some(made.clone()), env, conn.caller(id), &conn.out)
    });
    // 开不成：刚建的工作树和分支一起删掉（还没人动过）
    let created = opened.inspect_err(|_| {
        if fresh {
            let repo = std::path::Path::new(&made.repo);
            crate::worktree::remove(repo, &made.path, Some(&made.branch), Some(&made.base));
        }
    })?;
    if let Some(session) = created {
        if let Some(archive) = &params.archive {
            shared.archive.continue_from(&session, archive);
        }
        let name = params
            .start
            .as_ref()
            .map_or("", |start| start.name.as_str());
        match (prep && !setup.prep.is_empty(), params.launch) {
            (true, first) => {
                crate::tasks::type_prep(session, setup.prep, first, name, &params.shell)
            }
            (false, Some(first)) => crate::tasks::type_first(session, first, name, &params.shell),
            (false, None) => {}
        }
    }
    Ok(())
}

/// 拷不进工作树的文件记日志（终端里没处写）。
fn log_failed(made: &fr_core::worktree::Made, failed: &[String]) {
    for line in failed {
        crate::daemon::log(&format!("工作树 {} 拷文件失败：{line}", made.path));
    }
}

fn term_env(shared: &Shared, conn: &Conn) -> Vec<(String, String)> {
    let sock = conn.auth_sock.locked().clone();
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
    conn.running.locked().insert(id, Stop::Kill(killer));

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
        conn.running.locked().remove(&id);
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
    version_of(&fr_core::git::program())
        .or_else(refind_git)
        .unwrap_or_default()
}

/// `program --version` 的输出；起不来、出错是 None。
fn version_of(program: &std::ffi::OsStr) -> Option<String> {
    let mut cmd = Command::new(program);
    fr_core::ssh::no_window(&mut cmd);
    cmd.arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// 起不来 git 时再找一次，找到了回它的 `--version`。Windows：常驻进程启动以后才装的 git 不在它自己的
/// PATH 里，照注册表现在的 PATH 找；找到了以后起 git 都用它（[`fr_core::git::set_program`]）。装好以后
/// 重新连接、在 Git 页点「重试」就行，不用重启常驻进程。
pub(crate) fn refind_git() -> Option<String> {
    #[cfg(windows)]
    if let Some(git) = crate::win::fresh_program("git.exe")
        && let Some(found) = version_of(git.as_os_str())
    {
        crate::daemon::log(&format!("找到新装的 git：{}", git.display()));
        fr_core::git::set_program(git);
        return Some(found);
    }
    None
}

#[cfg(test)]
#[path = "conn_tunnel_tests.rs"]
mod tunnel_tests;

#[cfg(test)]
#[path = "conn_write_tests.rs"]
mod write_tests;

#[cfg(test)]
#[path = "conn_prep_tests.rs"]
mod prep_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::tests::fake_registry;
    use fr_core::events::StateFeed;
    use fr_core::protocol::{TermExit, TermOpened};
    use fr_core::store::Store;

    /// 测试里的一个客户端：往 `to` 写请求，从 `from` 读响应。
    pub(super) struct Client {
        pub(super) to: Box<dyn Write + Send>,
        pub(super) from: BufReader<Box<dyn Read + Send>>,
        pub(super) next: u64,
    }

    pub(super) fn connect(shared: &Arc<Shared>) -> Client {
        let (request_reader, request_writer) = std::io::pipe().unwrap();
        let (response_reader, response_writer) = std::io::pipe().unwrap();
        let shared = shared.clone();
        std::thread::spawn(move || serve(&shared, request_reader, response_writer, || {}));
        Client {
            to: Box::new(request_writer),
            from: BufReader::new(Box::new(response_reader)),
            next: 1,
        }
    }

    impl Client {
        pub(super) fn send(&mut self, method: &str, params: Value, payload: &[u8]) -> u64 {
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

        pub(super) fn next(&mut self) -> (Response, Vec<u8>) {
            protocol::read_message::<_, Response>(&mut self.from)
                .unwrap()
                .expect("连接关了")
        }

        /// 下一条消息；连接到头了是 None。
        pub(super) fn next_or_end(&mut self) -> Option<(Response, Vec<u8>)> {
            protocol::read_message::<_, Response>(&mut self.from).unwrap()
        }

        /// 下一条消息照原样读（不是 v1 格式的）。
        fn next_raw(&mut self) -> Value {
            use std::io::BufRead as _;
            let mut line = String::new();
            self.from.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        }

        pub(super) fn call(&mut self, method: &str, params: Value) -> Value {
            let id = self.send(method, params, &[]);
            let (response, _) = self.next();
            assert_eq!(response.id, id);
            assert_eq!(response.error, None);
            response.result.unwrap()
        }
    }

    pub(super) fn wait_until(what: &str, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !check() {
            assert!(Instant::now() < deadline, "等不到：{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn 两个客户端同时被问_一个没答不挡另一个() {
        let dir = files::tests::TempDir::new();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let newest = || *shared.conns.locked().keys().max().unwrap();
        let mut alice = connect(&shared);
        alice.call("hello", json!({ "api": protocol::API }));
        let a = newest();
        let mut bob = connect(&shared);
        bob.call("hello", json!({ "api": protocol::API }));
        let b = newest();
        // 两个客户端的 git 各要密码（客户端自己的标记是 `c<连接号>`）
        let prompt = |conn: u64| {
            let shared = shared.clone();
            std::thread::spawn(move || shared.prompted(&format!("c{conn}"), "Password: "))
        };
        let for_alice = prompt(a);
        let asked_alice = alice.next().0.ask.expect("要问 alice");
        // alice 还没答，bob 照样被问到
        let for_bob = prompt(b);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((bob.next().0.ask, bob));
        });
        let (asked_bob, mut bob) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("alice 没答，bob 就问不到");
        let asked_bob = asked_bob.expect("要问 bob");
        bob.send(
            "answer",
            json!({ "id": asked_bob.id, "answer": "pw-b" }),
            &[],
        );
        assert_eq!(for_bob.join().unwrap().as_deref(), Some("pw-b"));
        alice.send(
            "answer",
            json!({ "id": asked_alice.id, "answer": "pw-a" }),
            &[],
        );
        assert_eq!(for_alice.join().unwrap().as_deref(), Some("pw-a"));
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

    /// 订阅仓库：第一条是读到的快照；改了文件推改动（只推变了的对象）；只要头部的只有 `head`；
    /// `repo.status` 用订阅着的那份，不是仓库的报错、不影响别的。
    /// 仓库的其余读：diff 的几种两端（未暂存、已暂存、未跟踪、提交、两个提交、改名）、改动清单、
    /// 提交详情、追溯、文件树、文件内容（超过上限只给前面的）。补丁、内容在载荷里，位置对得上。
    #[test]
    fn 仓库的其余读_diff_详情_追溯_文件() {
        let dir = files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
        let commit = |message: &str| {
            git(&["add", "-A"]);
            git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-q",
                "-m",
                message,
            ]);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(repo.join("old name.txt"), "moved content here\n").unwrap();
        commit("first");
        std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        commit("second\n\nbody line");
        // 未暂存、已暂存、未跟踪、改名各一个
        std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        git(&["mv", "old name.txt", "new name.txt"]);
        std::fs::write(repo.join("b.txt"), "staged\n").unwrap();
        git(&["add", "b.txt"]);
        std::fs::write(repo.join("u.txt"), "untracked\n").unwrap();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let path = repo.to_string_lossy().to_string();
        let mut client = connect(&shared);
        let mut call = |method: &str, params: Value| -> (Value, Vec<u8>) {
            let id = client.send(method, params, &[]);
            let (response, payload) = client.next();
            assert_eq!(response.id, id);
            assert_eq!(response.error, None, "{method}");
            (response.result.unwrap(), payload)
        };
        let diff = |result: Value| -> fr_core::repo::DiffResult {
            serde_json::from_value(result).unwrap()
        };
        let part = |payload: &[u8], start: u64, len: u64| {
            String::from_utf8_lossy(&payload[start as usize..(start + len) as usize]).to_string()
        };

        // 未暂存：工作区比暂存区
        let (result, patch) = call("repo.diff", json!({ "repo": path, "to": "worktree" }));
        let unstaged = diff(result);
        assert_eq!(unstaged.files.len(), 1);
        let file = &unstaged.files[0];
        assert_eq!(
            (file.path.as_str(), file.added, file.removed),
            ("a.txt", 1, 0)
        );
        assert!(part(&patch, file.hunks[0].start, file.hunks[0].len).contains("+four"));

        // 已暂存：暂存区比 HEAD，带改名
        let (result, _) = call("repo.diff", json!({ "repo": path, "to": "index" }));
        let staged = diff(result);
        let names: Vec<(&str, Option<&str>, fr_core::diff::Status)> = (staged.files.iter())
            .map(|f| (f.path.as_str(), f.old_path.as_deref(), f.status))
            .collect();
        assert!(
            names.contains(&("b.txt", None, fr_core::diff::Status::Added)),
            "{names:?}"
        );
        assert!(
            names.contains(&(
                "new name.txt",
                Some("old name.txt"),
                fr_core::diff::Status::Renamed
            )),
            "{names:?}"
        );

        // 未跟踪：空的比工作区
        let (result, patch) = call(
            "repo.diff",
            json!({ "repo": path, "from": "empty", "to": "worktree", "paths": ["u.txt"] }),
        );
        let untracked = diff(result);
        assert_eq!(untracked.files[0].status, fr_core::diff::Status::Added);
        assert!(String::from_utf8_lossy(&patch).contains("+untracked"));

        // 提交：不给 from 比第一个父提交；根提交比空的
        let log: fr_core::repo::LogPage =
            serde_json::from_value(call("repo.log", json!({ "repo": path })).0).unwrap();
        let (second, first) = (log.items[0].id.clone(), log.items[1].id.clone());
        let (result, _) = call(
            "repo.diff",
            json!({ "repo": path, "to": { "commit": second } }),
        );
        let changed = diff(result);
        assert_eq!((changed.files.len(), changed.files[0].added), (1, 1));
        let (result, _) = call(
            "repo.diff",
            json!({ "repo": path, "to": { "commit": first } }),
        );
        assert_eq!(diff(result).files.len(), 2);
        // 两个提交、整个文件、上限
        let (result, patch) = call(
            "repo.diff",
            json!({ "repo": path, "from": { "commit": first }, "to": { "commit": second }, "context": 1000000 }),
        );
        let whole = diff(result);
        assert!(part(&patch, whole.files[0].start, whole.files[0].len).contains(" three"));
        let (result, patch) = call(
            "repo.diff",
            json!({ "repo": path, "to": { "commit": first }, "max_bytes": 10 }),
        );
        let cut = diff(result);
        assert!(cut.truncated && cut.files.iter().all(|f| f.omitted) && patch.is_empty());

        // 改动清单：已暂存的，带增删行数
        let files = call("repo.diff.files", json!({ "repo": path, "to": "index" })).0;
        let files: Vec<fr_core::repo::ChangedFile> =
            serde_json::from_value(files["items"].clone()).unwrap();
        let b = files.iter().find(|f| f.path == "b.txt").unwrap();
        assert_eq!((b.added, b.removed), (Some(1), Some(0)));

        // 提交详情：几个一起，说明是完整的
        let details = call(
            "repo.commit.get",
            json!({ "repo": path, "ids": [second, first] }),
        )
        .0;
        let details: Vec<fr_core::show::Details> =
            serde_json::from_value(details["items"].clone()).unwrap();
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].message, "second\n\nbody line");
        assert_eq!(details[0].parents, std::slice::from_ref(&first));

        // 追溯：工作区的，最后一行还没提交
        let (result, lines) = call("repo.blame", json!({ "repo": path, "path": "a.txt" }));
        let blame: fr_core::repo::BlameResult = serde_json::from_value(result).unwrap();
        let text: Vec<&[u8]> = lines.split(|&b| b == b'\n').collect();
        assert_eq!(text, [&b"one"[..], b"TWO", b"three", b"four"]);
        let owner = |line: usize| &blame.commits[blame.lines[line][0] as usize];
        assert_eq!(owner(1).id, second);
        assert!(owner(3).uncommitted());

        // 文件树、文件内容
        let tree = call("repo.tree.list", json!({ "repo": path, "rev": first })).0;
        assert_eq!(tree["items"], json!(["a.txt", "old name.txt"]));
        let (result, content) = call(
            "repo.blob.get",
            json!({ "repo": path, "path": "a.txt", "rev": second }),
        );
        assert_eq!(content, b"one\nTWO\nthree\n");
        assert_eq!(result["size"], json!(14));
        let (result, content) = call("repo.blob.get", json!({ "repo": path, "path": "b.txt" }));
        assert_eq!(
            (content.as_slice(), result["truncated"].is_null()),
            (&b"staged\n"[..], true)
        );
        let (result, content) = call(
            "repo.blob.get",
            json!({ "repo": path, "path": "a.txt", "rev": second, "max_bytes": 4 }),
        );
        assert_eq!(
            (content.as_slice(), result["truncated"].clone()),
            (&b"one\n"[..], json!(true))
        );
        assert_eq!(result["size"], json!(14));

        // 写法不对的提交、两端一样：参数错
        for params in [
            json!({ "repo": path, "to": { "commit": "--output=x" } }),
            json!({ "repo": path, "from": "index", "to": "index" }),
        ] {
            let id = client.send("repo.diff", params, &[]);
            let (response, _) = client.next();
            assert_eq!(response.id, id);
            assert_eq!(
                response.error.map(|err| err.code),
                Some(ErrorCode::BadRequest)
            );
        }
    }

    /// 找回、影响预览、文件清单、认仓库根，提交前后看的（作者、钩子、合并说明、含某提交的分支、
    /// 暂存了什么）：真 git 读出来对得上。
    #[test]
    fn 仓库的其余读_找回_影响_文件_提交前后() {
        let dir = files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(repo.join("a").join("b")).unwrap();
        let git = |args: &[&str]| {
            String::from_utf8_lossy(&fr_core::git::run(&repo, args).unwrap()).into_owned()
        };
        let commit = |message: &str| {
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", message]);
            git(&["rev-parse", "HEAD"]).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "core.autocrlf", "false"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@e"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        let first = commit("first");
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let second = commit("second");
        // 建个分支提交一个，回来删掉分支：那个提交只在 HEAD 的记录里
        git(&["checkout", "-q", "-b", "side"]);
        std::fs::write(repo.join("s.txt"), "side\n").unwrap();
        let side = commit("on side");
        git(&["checkout", "-q", "main"]);
        git(&["branch", "-q", "-D", "side"]);
        // 谁都不指着、记录里也没有的提交
        let tree = git(&["rev-parse", "HEAD^{tree}"]).trim().to_string();
        let lost = git(&["commit-tree", &tree, "-p", &first, "-m", "lost work"])
            .trim()
            .to_string();
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let path = repo.to_string_lossy().to_string();
        let client = std::cell::RefCell::new(connect(&shared));
        let send = |method: &str, params: Value| {
            let mut client = client.borrow_mut();
            let id = client.send(method, params, &[]);
            let (response, _) = client.next();
            assert_eq!(response.id, id);
            response
        };
        let call = |method: &str, params: Value| -> Value {
            let response = send(method, params);
            assert_eq!(response.error, None, "{method}");
            response.result.unwrap()
        };

        // 记录：新的在前，HEAD 和分支的都有
        let log = call("repo.reflog", json!({ "repo": path, "limit": 50 }));
        let log: Vec<fr_core::repo::ReflogEntry> =
            serde_json::from_value(log["items"].clone()).unwrap();
        assert_eq!(log[0].reference, "HEAD");
        assert!(
            log[0]
                .action
                .starts_with("checkout: moving from side to main"),
            "{log:?}"
        );
        assert!(
            log.iter()
                .any(|entry| entry.reference == "main" && entry.id == second)
        );
        assert!(
            log.iter()
                .any(|entry| entry.id == side && entry.subject == "on side")
        );
        // 不在任何分支上的：删掉的分支上那个；不存在的跳过
        let missing = "0".repeat(40);
        let off = call(
            "repo.commit.unreachable",
            json!({ "repo": path, "ids": [side, second, missing] }),
        );
        assert_eq!(off["items"], json!([side]));
        // 零散的提交
        let loose = call("repo.dangling", json!({ "repo": path }));
        let loose: Vec<fr_core::repo::CommitRow> =
            serde_json::from_value(loose["items"].clone()).unwrap();
        assert_eq!(loose.len(), 1, "{loose:?}");
        assert_eq!(
            (loose[0].id.as_str(), loose[0].subject.as_str()),
            (lost.as_str(), "lost work")
        );
        assert_eq!(loose[0].parents, std::slice::from_ref(&first));
        // 详情：不存在的跳过
        let found = call(
            "repo.commit.get",
            json!({ "repo": path, "ids": [missing, second], "skip_missing": true }),
        );
        assert_eq!(found["items"].as_array().unwrap().len(), 1);
        assert_eq!(found["items"][0]["id"], json!(second));

        // 影响预览：没有远程，都没推送；记下远程分支以后算推送过的
        let impact = |pushed: bool| -> fr_core::repo::Impact {
            let ask =
                json!({ "repo": path, "range": ["main", format!("^{first}")], "pushed": pushed });
            serde_json::from_value(call("repo.impact", ask)).unwrap()
        };
        let none = impact(true);
        assert_eq!((none.total, none.pushed), (1, Some(0)));
        assert_eq!(none.commits[0].commit.subject, "second");
        assert!(!none.commits[0].pushed);
        git(&["update-ref", "refs/remotes/origin/main", &second]);
        git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        let pushed = impact(true);
        assert_eq!(pushed.pushed, Some(1));
        assert!(pushed.commits[0].pushed);
        assert_eq!(impact(false).pushed, None);
        let bad = send("repo.impact", json!({ "repo": path, "range": ["--all"] }));
        assert_eq!(bad.error.map(|err| err.code), Some(ErrorCode::BadRequest));

        // 含某提交的分支：远程的不算 origin/HEAD
        let remote = call(
            "repo.branch.contains",
            json!({ "repo": path, "commit": second, "remote": true }),
        );
        assert_eq!(remote["items"], json!(["origin/main"]));
        let local = call(
            "repo.branch.contains",
            json!({ "repo": path, "commit": first }),
        );
        assert_eq!(local["items"], json!(["main"]));

        // 文件清单：跟踪着的、加上未跟踪的、被忽略的（目录列一项）
        std::fs::write(repo.join(".gitignore"), "build/\n").unwrap();
        std::fs::write(repo.join("u.txt"), "u\n").unwrap();
        std::fs::create_dir_all(repo.join("build")).unwrap();
        std::fs::write(repo.join("build").join("x.o"), "x").unwrap();
        let list =
            |kind: &str| call("repo.files", json!({ "repo": path, "kind": kind }))["items"].clone();
        assert_eq!(list("tracked"), json!(["a.txt"]));
        assert_eq!(list("all"), json!([".gitignore", "a.txt", "u.txt"]));
        assert_eq!(list("ignored"), json!(["build/"]));

        // 暂存了什么：HEAD 和暂存了的文件（未跟踪的不读）
        std::fs::write(repo.join("a.txt"), "three\n").unwrap();
        git(&["add", "a.txt"]);
        let staged: fr_core::repo::Staged =
            serde_json::from_value(call("repo.staged", json!({ "repo": path }))).unwrap();
        assert_eq!(staged.head.as_deref(), Some(second.as_str()));
        assert_eq!(staged.items.len(), 1);
        assert_eq!(staged.items[0].path, "a.txt");
        assert!(staged.items[0].index.is_some());

        // 作者
        let ident = call("repo.ident", json!({ "repo": path }));
        assert_eq!(ident["author"], json!({ "name": "t", "email": "t@e" }));

        // 钩子：能执行的才算（Windows 上看开头的 `#!`）；名字不对是参数错
        let hooks = repo.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(hooks.join("commit-msg"), "no shebang\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(hooks.join("pre-commit"), mode).unwrap();
        }
        let present = call(
            "repo.hooks",
            json!({ "repo": path, "names": ["pre-commit", "commit-msg", "pre-push"] }),
        );
        assert_eq!(present["items"], json!(["pre-commit"]));
        let bad = send("repo.hooks", json!({ "repo": path, "names": ["../x"] }));
        assert_eq!(bad.error.map(|err| err.code), Some(ErrorCode::BadRequest));

        // 合并说明：没有是空的；有的去掉注释行
        assert_eq!(call("repo.op.message", json!({ "repo": path })), json!({}));
        let merge_msg = repo.join(".git").join("MERGE_MSG");
        std::fs::write(&merge_msg, "Merge branch 'x'\n\n# Conflicts:\n#\ta.txt\n").unwrap();
        let message = call("repo.op.message", json!({ "repo": path }));
        assert_eq!(message["message"], json!("Merge branch 'x'"));

        // 认仓库根：子目录认出仓库根；不在仓库里的没有；目录不在、是仓库却打不开的报错
        let root =
            |at: &std::path::Path| call("repo.locate", json!({ "path": at.to_string_lossy() }));
        let found = root(&repo.join("a").join("b"));
        let found = found["root"].as_str().unwrap().to_string();
        assert_eq!(
            std::fs::canonicalize(found).unwrap(),
            std::fs::canonicalize(&repo).unwrap()
        );
        let plain = dir.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(root(&plain), json!({}));
        let gone = dir.0.join("gone");
        let error = send("repo.locate", json!({ "path": gone.to_string_lossy() }))
            .error
            .unwrap();
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(!gone.exists(), "不在的目录不能建出来");
        let bare = dir.0.join("bare.git");
        std::fs::create_dir_all(&bare).unwrap();
        fr_core::git::run(&bare, &["init", "-q", "--bare"]).unwrap();
        for at in [bare, repo.join(".git")] {
            let response = send("repo.locate", json!({ "path": at.to_string_lossy() }));
            assert!(response.error.is_some(), "{at:?}");
        }
    }

    /// 几个仓库一起拉取：落后的快进、分叉的不动、没有上游的跳过、不是仓库的报错，一项不影响别的；
    /// 回操作编号，`operation.wait` 流到做完；获取也一样。
    #[test]
    fn 几个仓库一起拉取_只快进_各报各的() {
        let dir = files::tests::TempDir::new();
        let run = |dir: &std::path::Path, args: &[&str]| {
            fr_core::git::run(dir, args).unwrap();
        };
        let commit = |dir: &std::path::Path, file: &str, text: &str| {
            std::fs::write(dir.join(file), text).unwrap();
            run(dir, &["add", "-A"]);
            run(
                dir,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@e",
                    "commit",
                    "-q",
                    "-m",
                    text,
                ],
            );
        };
        let origin = dir.0.join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        run(&origin, &["init", "-q", "--bare", "-b", "main"]);
        let seed = dir.0.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        run(&seed, &["init", "-q", "-b", "main"]);
        commit(&seed, "a.txt", "1");
        run(
            &seed,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        run(&seed, &["push", "-q", "-u", "origin", "main"]);
        let clone = |name: &str| {
            let path = dir.0.join(name);
            run(&dir.0, &["clone", "-q", &origin.to_string_lossy(), name]);
            path
        };
        let (behind, diverged) = (clone("behind"), clone("diverged"));
        commit(&seed, "a.txt", "2");
        run(&seed, &["push", "-q", "origin", "main"]);
        commit(&diverged, "b.txt", "local");
        let lonely = dir.0.join("lonely");
        std::fs::create_dir_all(&lonely).unwrap();
        run(&lonely, &["init", "-q", "-b", "main"]);
        commit(&lonely, "a.txt", "1");
        let missing = dir.0.join("missing");

        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let mut client = connect(&shared);
        let paths: Vec<String> = [&behind, &diverged, &lonely, &missing]
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let started: fr_core::operation::Operation =
            serde_json::from_value(client.call("repo.pull", json!({ "repos": paths }))).unwrap();
        assert_eq!(started.items.len(), 4);
        let wait = client.send("operation.wait", json!({ "id": started.id }), &[]);
        let done: fr_core::operation::Operation = loop {
            let (response, _) = client.next();
            assert_eq!(response.id, wait);
            assert_eq!(response.error, None);
            if !response.chunk {
                break serde_json::from_value(response.result.unwrap()).unwrap();
            }
        };
        assert!(done.done);
        let outcome = |ix: usize| done.items[ix].outcome.clone().unwrap_or_default();
        assert_eq!(
            [outcome(0), outcome(1), outcome(2), outcome(3)],
            ["fast_forwarded", "diverged", "no_upstream", "failed"],
            "{done:?}"
        );
        assert!(done.failed());
        assert_eq!(std::fs::read_to_string(behind.join("a.txt")).unwrap(), "2");
        // 分叉的没动
        assert!(diverged.join("b.txt").exists());
        assert_eq!(
            std::fs::read_to_string(diverged.join("a.txt")).unwrap(),
            "1"
        );

        // 再拉一次：已是最新
        let again: fr_core::operation::Operation = serde_json::from_value(
            client.call("repo.pull", json!({ "repos": [paths[0].clone()] })),
        )
        .unwrap();
        let now = loop {
            let now: fr_core::operation::Operation =
                serde_json::from_value(client.call("operation.get", json!({ "id": again.id })))
                    .unwrap();
            if now.done {
                break now;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(now.items[0].outcome.as_deref(), Some("up_to_date"));

        // 获取：分叉的那个也取得到
        let fetch: fr_core::operation::Operation = serde_json::from_value(client.call(
            "repo.fetch",
            json!({ "repos": [paths[1].clone()], "prune": true }),
        ))
        .unwrap();
        let wait = client.send("operation.wait", json!({ "id": fetch.id }), &[]);
        let done: fr_core::operation::Operation = loop {
            let (response, _) = client.next();
            assert_eq!(response.id, wait);
            if !response.chunk {
                break serde_json::from_value(response.result.unwrap()).unwrap();
            }
        };
        assert_eq!(
            done.items[0].outcome.as_deref(),
            Some("fetched"),
            "{done:?}"
        );

        let gone = client.send("operation.get", json!({ "id": "o999" }), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, gone);
        assert_eq!(
            response.error.map(|err| err.code),
            Some(ErrorCode::NotFound)
        );
    }

    /// 提交历史按页取：几页拼起来和一次取完一样（行、父提交、图）；贮藏插在它的 HEAD 上面；只看第一
    /// 父不画合并进来的；文件历史连成一条线；找得到；游标乱写报参数错。
    #[test]
    fn 提交历史按页取_拼起来和一次取完一样() {
        let dir = files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
        let commit = |file: &str, text: &str, message: &str| {
            std::fs::write(repo.join(file), text).unwrap();
            git(&["add", "."]);
            git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-q",
                "-m",
                message,
            ]);
        };
        git(&["init", "-q", "-b", "main"]);
        commit("a.txt", "1", "c1");
        git(&["checkout", "-q", "-b", "feature"]);
        // 内容和 a.txt 不同：一样的话文件历史（--follow）当成从 a.txt 改名来的
        commit("b.txt", "feature 1", "x1");
        commit("b.txt", "feature 2", "x2");
        git(&["checkout", "-q", "main"]);
        commit("a.txt", "2", "c2");
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            "feature",
        ]);
        commit("a.txt", "3", "c3");
        std::fs::write(repo.join("a.txt"), "dirty").unwrap();
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "stash",
            "push",
            "-q",
            "-m",
            "wip",
        ]);
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let path = repo.to_string_lossy().to_string();
        let mut client = connect(&shared);
        let page = |client: &mut Client, params: Value| -> fr_core::repo::LogPage {
            serde_json::from_value(client.call("repo.log", params)).unwrap()
        };

        let whole = page(&mut client, json!({ "repo": path, "limit": 100 }));
        let subjects: Vec<&str> = whole.items.iter().map(|row| row.subject.as_str()).collect();
        assert_eq!(subjects, ["c3", "merge", "c2", "x2", "x1", "c1"]);
        assert_eq!((whole.total, whole.next_cursor.as_deref()), (Some(6), None));
        assert_eq!(whole.lanes, 2);
        assert_eq!(whole.items[1].parents.len(), 2);

        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let next = page(
                &mut client,
                json!({ "repo": path, "limit": 4, "cursor": cursor }),
            );
            assert_eq!(next.snapshot, whole.snapshot);
            rows.extend(next.items);
            match next.next_cursor {
                Some(more) => cursor = Some(more),
                None => break,
            }
        }
        assert_eq!(rows, whole.items);

        let stashed = page(
            &mut client,
            json!({ "repo": path, "view": { "stashes": true } }),
        );
        let ids: Vec<(&str, bool)> = (stashed.items.iter())
            .map(|row| (row.subject.as_str(), row.stash))
            .collect();
        assert_eq!(ids[0], ("On main: wip", true));
        assert_eq!(ids[1], ("c3", false));
        assert_eq!(stashed.items[0].parents, [stashed.items[1].id.clone()]);
        assert_ne!(stashed.snapshot, whole.snapshot);

        // 只看第一父：全部分支里 feature 自己也是起点，从 HEAD 往回才只剩主线
        let main_line = page(
            &mut client,
            json!({ "repo": path, "view": { "first_parent": true, "refs": ["HEAD"] } }),
        );
        let subjects: Vec<&str> = main_line
            .items
            .iter()
            .map(|row| row.subject.as_str())
            .collect();
        assert_eq!(subjects, ["c3", "merge", "c2", "c1"]);
        assert_eq!(main_line.lanes, 1);

        let file = page(
            &mut client,
            json!({ "repo": path, "view": { "file": "b.txt" } }),
        );
        let subjects: Vec<&str> = file.items.iter().map(|row| row.subject.as_str()).collect();
        assert_eq!(subjects, ["x2", "x1"]);
        assert!(file.items.iter().all(|row| row.graph.lane == 0));

        // 找的字里带着十六进制以外的字母：不会碰巧是哪个提交号的开头
        let found = client.call("repo.log.find", json!({ "repo": path, "text": "X1" }));
        assert_eq!(found["row"], json!(4));
        assert_eq!(found["snapshot"], json!(whole.snapshot));
        let back = client.call(
            "repo.log.find",
            json!({ "repo": path, "text": "merge", "backward": true, "cursor": format!("{}:3", whole.snapshot) }),
        );
        assert_eq!(back["row"], json!(1));
        let by_id = client.call(
            "repo.log.find",
            json!({ "repo": path, "text": &whole.items[5].id[..8], "by_id": true }),
        );
        assert_eq!(by_id["row"], json!(5));
        // 全部匹配：行号全给，`row` 照旧是游标那一行起的第一个
        let all = client.call(
            "repo.log.find",
            json!({ "repo": path, "text": "x", "all": true, "cursor": format!("{}:4", whole.snapshot) }),
        );
        assert_eq!(all["rows"], json!([3, 4]));
        assert_eq!(all["row"], json!(4));
        // 游标里的行号再大也不出错
        let far = format!("{}:{}", whole.snapshot, usize::MAX);
        let back = client.call(
            "repo.log.find",
            json!({ "repo": path, "text": "x", "backward": true, "cursor": &far }),
        );
        assert_eq!(back["row"], json!(4));
        let past = client.call("repo.log", json!({ "repo": path, "cursor": &far }));
        assert_eq!(past["items"], json!([]));
        assert_eq!(past.get("next_cursor"), None);

        // 没有上游：都是空的
        let pending = client.call("repo.pending", json!({ "repo": path }));
        assert_eq!(pending, json!({ "ahead": [], "behind": [] }));

        let bad = client.send("repo.log", json!({ "repo": path, "cursor": "x" }), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, bad);
        assert_eq!(
            response.error.map(|err| err.code),
            Some(ErrorCode::BadRequest)
        );
        // 游标的快照对不上现在的历史：前端要从头取
        let stale = client.send("repo.log", json!({ "repo": path, "cursor": "0000:3" }), &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, stale);
        assert_eq!(
            response.error.map(|err| err.code),
            Some(ErrorCode::Conflict)
        );
    }

    #[test]
    fn 订阅仓库_先给快照_改了只推改动() {
        let dir = files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("tracked.txt"), "1").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            "first",
        ]);
        let (terms, _) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            "1.0.0-abc".into(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("workspaces.json")),
        );
        let path = repo.to_string_lossy().to_string();
        let mut client = connect(&shared);
        let id = client.send(
            "events.subscribe",
            json!({ "topics": ["repo"], "repo": path }),
            &[],
        );
        let (first, _) = client.next();
        assert_eq!((first.id, first.chunk), (id, true), "{first:?}");
        let event: fr_core::events::Event = serde_json::from_value(first.result.unwrap()).unwrap();
        let snapshot: Vec<fr_core::events::Item> =
            serde_json::from_value(event.snapshot.expect("第一条是快照")).unwrap();
        let find = |items: &[fr_core::events::Item], kind: &str, id: &str| {
            (items.iter())
                .find(|item| item.kind == kind && item.id == id)
                .cloned()
        };
        let head: fr_core::repo::Head =
            serde_json::from_value(find(&snapshot, "head", "").unwrap().data.unwrap()).unwrap();
        assert_eq!(head.branch.as_deref(), Some("main"));
        assert_eq!(
            head.last.as_ref().map(|last| last.subject.as_str()),
            Some("first")
        );
        assert_eq!(head.changes, 0);
        assert!(find(&snapshot, "branch", "main").is_some());
        assert!(snapshot.iter().all(|item| item.kind != "file"));

        // 另一个前端同开这个仓库：两边都收到推的改动
        let mut second = connect(&shared);
        let id = second.send(
            "events.subscribe",
            json!({ "topics": ["repo"], "repo": path }),
            &[],
        );
        let (first, _) = second.next();
        assert_eq!((first.id, first.chunk), (id, true), "{first:?}");
        let (tx, rx) = std::sync::mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || while tx.send((0, client.next().0)).is_ok() {});
        std::thread::spawn(move || while tx2.send((1, second.next().0)).is_ok() {});
        // 等监听装好
        std::thread::sleep(Duration::from_millis(800));
        std::fs::write(repo.join("new.txt"), "x").unwrap();
        let mut got: [Option<Vec<fr_core::events::Item>>; 2] = [None, None];
        while got.iter().any(Option::is_none) {
            let (who, pushed) = rx.recv_timeout(Duration::from_secs(10)).expect("改了没推");
            let event: fr_core::events::Event =
                serde_json::from_value(pushed.result.unwrap()).unwrap();
            let changes: Vec<fr_core::events::Item> =
                serde_json::from_value(event.changes.expect("推的是改动")).unwrap();
            if find(&changes, "file", "new.txt").is_some() {
                got[who] = Some(changes);
            }
        }
        let changes = got[0].take().unwrap();
        let file: fr_core::status::Entry =
            serde_json::from_value(find(&changes, "file", "new.txt").unwrap().data.unwrap())
                .unwrap();
        assert_eq!(file.unstaged, Some(fr_core::status::Kind::Untracked));
        let head: fr_core::repo::Head =
            serde_json::from_value(find(&changes, "head", "").unwrap().data.unwrap()).unwrap();
        assert_eq!(head.counts.untracked, 1);
        // 没变的不推
        assert!(find(&changes, "branch", "main").is_none(), "{changes:?}");

        // 只要头部的：快照里只有 head，计数是新的
        let mut other = connect(&shared);
        let id = other.send(
            "events.subscribe",
            json!({ "topics": ["repo"], "repo": path, "summary": true }),
            &[],
        );
        let (first, _) = other.next();
        assert_eq!(first.id, id);
        let event: fr_core::events::Event = serde_json::from_value(first.result.unwrap()).unwrap();
        let snapshot: Vec<fr_core::events::Item> =
            serde_json::from_value(event.snapshot.unwrap()).unwrap();
        assert_eq!(snapshot.len(), 1, "{snapshot:?}");
        let head: fr_core::repo::Head =
            serde_json::from_value(snapshot[0].data.clone().unwrap()).unwrap();
        assert_eq!(head.changes, 1);

        let missing = dir.0.join("none").to_string_lossy().to_string();
        let status = other.call("repo.status", json!({ "repos": [path, missing] }));
        let items: Vec<fr_core::repo::StatusItem> =
            serde_json::from_value(status["items"].clone()).unwrap();
        assert_eq!(items[0].head.as_ref().map(|head| head.changes), Some(1));
        assert!(
            items[1].head.is_none() && items[1].error.is_some(),
            "{items:?}"
        );

        // 订阅里混别的主题、不给仓库：参数错
        let bad = other.send(
            "events.subscribe",
            json!({ "topics": ["repo", "state"], "repo": path }),
            &[],
        );
        let (response, _) = other.next();
        assert_eq!(response.id, bad);
        assert_eq!(
            response.error.map(|err| err.code),
            Some(ErrorCode::BadRequest)
        );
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
        let mut capabilities = vec![
            protocol::CAP_PROXY,
            protocol::CAP_HOSTS,
            protocol::CAP_SKILL,
            protocol::CAP_GIT,
            protocol::CAP_GIT_WRITE,
        ];
        if cfg!(windows) {
            capabilities.push(protocol::CAP_LOGON);
        }
        capabilities.extend([
            protocol::CAP_AWAKE,
            protocol::CAP_TASK_CHECK,
            protocol::CAP_SLEEP,
            protocol::CAP_HANDOFF,
            protocol::CAP_WORKTREE,
            protocol::CAP_PROGRAMS,
            protocol::CAP_HOOKS,
            protocol::CAP_TERM_SLEEP,
            protocol::CAP_TERM_WAKE,
            protocol::CAP_TERM_ARGV,
            protocol::CAP_CHAT_UNQUEUE,
            protocol::CAP_FS_MODE,
            protocol::CAP_REPO_VARS,
            protocol::CAP_PAIR,
            protocol::CAP_SSH_PAIR,
        ]);
        assert_eq!(hello.capabilities, capabilities);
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
        let fake = fakes.locked()[0].clone();
        wait_until("开始读输出", || fake.session.locked().is_some());
        let session = fake.session.locked().clone().unwrap();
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
            std::mem::take(&mut *fake.written.locked()),
            b"\x1b[200~a\nb\x1b[201~\r"
        );
        // 按键：方向键照应用模式发
        let keys = json!({ "term": term, "keys": ["Up", "Ctrl+C", "Enter"] });
        client.call("term.keys", keys);
        assert_eq!(std::mem::take(&mut *fake.written.locked()), b"\x1bOA\x03\r");
        // 有不认识的键名：一个也不按
        let bad = json!({ "term": term, "keys": ["Enter", "Hyper+X"] });
        client.send("term.keys", bad, &[]);
        let error = client.next().0.error.unwrap();
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert!(fake.written.locked().is_empty());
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
        let saved = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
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
    fn 主机的密码_存_问_清除_登录方式改了_主机删了就不留() {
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
        let server = |id: &str, destination: &str, password_auth: bool| json!({ "id": id, "name": id, "destination": destination, "password_auth": password_auth });
        let add = |server: Value| json!({ "op": "add_server", "server": server });
        let set = |server: Value| json!({ "ops": [{ "op": "set_server", "server": server }] });
        let listed = json!({ "ops": [
            add(server("s1", "u@one", true)),
            add(server("s2", "u@two", false)),
        ]});
        client.call("state.apply", listed);
        let status = |client: &mut Client, host: &str| {
            client.call("host.secret.status", json!({ "host": host }))["status"].clone()
        };
        let refused = |client: &mut Client, method: &str, params: Value| {
            client.send(method, params, &[]);
            client.next().0.error.expect("应该不行").code
        };
        let kept = |id: &str| {
            let store = shared.workspaces.get();
            shared.hosts.secret(store.server(id).unwrap())
        };
        assert_eq!(status(&mut client, "s1"), "absent");

        // 存：回它现在的情况；取只给拨号用
        let ask = json!({ "host": "s1", "secret": "pw", "kind": "password" });
        assert_eq!(client.call("host.secret.set", ask)["status"], "usable");
        assert_eq!(kept("s1").as_deref(), Some("pw"));
        // 填的时候当它用密码登录，其实已经改成用密钥了：不存
        let wrong = json!({ "host": "s2", "secret": "pw", "kind": "password" });
        assert_eq!(
            refused(&mut client, "host.secret.set", wrong),
            ErrorCode::Conflict
        );
        assert_eq!(status(&mut client, "s2"), "absent");
        // 没说是哪一种：照主机现在的登录方式存
        let ask = json!({ "host": "s2", "secret": "口令" });
        assert_eq!(client.call("host.secret.set", ask)["status"], "usable");
        assert_eq!(kept("s2").as_deref(), Some("口令"));
        // 空的、名单里没有的主机
        let empty = json!({ "host": "s1", "secret": "" });
        assert_eq!(
            refused(&mut client, "host.secret.set", empty),
            ErrorCode::BadRequest
        );
        for method in [
            "host.secret.set",
            "host.secret.delete",
            "host.secret.status",
        ] {
            let nowhere = json!({ "host": "nope", "secret": "x" });
            assert_eq!(
                refused(&mut client, method, nowhere),
                ErrorCode::NotFound,
                "{method}"
            );
        }

        // 改名字：不动它。改了地址：旧密码不留
        let mut renamed = server("s1", "u@one", true);
        renamed["name"] = json!("改了名");
        client.call("state.apply", set(renamed));
        assert_eq!(status(&mut client, "s1"), "usable");
        client.call("state.apply", set(server("s1", "u@elsewhere", true)));
        assert_eq!(status(&mut client, "s1"), "absent");
        assert_eq!(kept("s1"), None);
        // 私钥口令：改地址照用，换了私钥文件不留
        client.call("state.apply", set(server("s2", "u@elsewhere", false)));
        assert_eq!(kept("s2").as_deref(), Some("口令"));
        let mut rekeyed = server("s2", "u@elsewhere", false);
        rekeyed["identity_file"] = json!("~/.ssh/other");
        client.call("state.apply", set(rekeyed));
        assert_eq!(status(&mut client, "s2"), "absent");

        // 清除
        let ask = json!({ "host": "s1", "secret": "pw2" });
        client.call("host.secret.set", ask);
        let cleared = client.call("host.secret.delete", json!({ "host": "s1" }));
        assert_eq!(cleared["status"], "absent");
        // 主机删了：存着的不留，文件也不留
        client.call("host.secret.set", json!({ "host": "s1", "secret": "pw3" }));
        let file = dir.0.join("host-secrets.json");
        assert!(file.exists());
        let remove = json!({ "ops": [{ "op": "remove_server", "id": "s1" }] });
        client.call("state.apply", remove);
        assert!(!file.exists());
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
        let fake = fakes.locked()[0].clone();
        // 「开好了」的回复比开始读输出早一步发出来（先接上再读，第一个字也不漏）
        wait_until("开始读输出", || fake.session.locked().is_some());
        let session = fake.session.locked().clone().unwrap();

        // 敲的字到了伪终端；输出回到客户端
        first.send("term.input", json!({ "term": opened.term }), b"echo hi\r");
        wait_until("输入写进伪终端", || {
            *fake.written.locked() == b"echo hi\r"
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
        wait_until("改大小", || fake.size.locked().is_some());
        let listed = first.call("session.list", json!({}));
        assert_eq!(listed["items"][0]["attached"], 1);
        assert_eq!(listed["items"][0]["cols"], 33);

        // 第一个客户端断开：会话还在，没人接着
        drop(first);
        wait_until("客户端断开", || shared.clients() == 0);
        assert_eq!(shared.terms.count(), 1);
        assert!(!*fake.killed.locked());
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
        assert!(*fake.killed.locked());
        session.finish(Some(0));
        let (response, _) = second.next();
        assert_eq!(response.id, stream);
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(exit.exit, Some(0));
        assert_eq!(shared.terms.count(), 0);
    }

    /// 一条链路上各个 `scope` 收到的消息：读到别的 `scope` 的先存着。
    struct Link {
        client: Client,
        seen: Vec<(Scope, Response, Vec<u8>)>,
    }

    impl Link {
        /// 往 `scope` 发一个请求，编号自己给（各个虚拟连接各编各的）。
        fn send(&mut self, scope: Scope, id: u64, method: &str, params: Value, payload: &[u8]) {
            let request = Request {
                id,
                method: method.into(),
                params,
                bytes: payload.len() as u64,
            };
            protocol::write_scoped(&mut self.client.to, scope, &request, payload).unwrap();
        }

        fn next(&mut self, scope: Scope) -> (Response, Vec<u8>) {
            if let Some(at) = self.seen.iter().position(|(seen, ..)| *seen == scope) {
                let (_, response, payload) = self.seen.remove(at);
                return (response, payload);
            }
            loop {
                let (got, response, payload) =
                    protocol::read_scoped::<_, Response>(&mut self.client.from)
                        .unwrap()
                        .expect("连接关了");
                if got == scope {
                    return (response, payload);
                }
                self.seen.push((got, response, payload));
            }
        }

        fn call(&mut self, scope: Scope, id: u64, method: &str, params: Value) -> Value {
            self.send(scope, id, method, params, &[]);
            let (response, _) = self.next(scope);
            assert_eq!(response.id, id);
            assert_eq!(response.error, None);
            response.result.unwrap()
        }

        fn fails(&mut self, scope: Scope, id: u64, method: &str, params: Value) -> ApiError {
            self.send(scope, id, method, params, &[]);
            let (response, _) = self.next(scope);
            assert_eq!(response.id, id);
            response.error.expect("应当失败")
        }
    }

    #[test]
    fn 一条链路上两个虚拟连接_各管各的_关一个不影响另一个() {
        const ROOT: Scope = protocol::ROOT;
        let dir = files::tests::TempDir::new();
        let (terms, fakes) = fake_registry();
        let shared = Shared::with_dirs(
            terms,
            None,
            String::new(),
            dir.0.clone(),
            Workspaces::new(dir.0.join("kuai").join("workspaces.json")),
        );
        let mut link = Link {
            client: connect(&shared),
            seen: Vec::new(),
        };
        link.call(ROOT, 1, "hello", json!({ "api": 1 }));
        // 开不了的：0 号、没说主版本
        link.fails(ROOT, 2, "scope.open", json!({ "scope": 0, "api": 1 }));
        let error = link.fails(ROOT, 2, "scope.open", json!({ "scope": 3 }));
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert_eq!(shared.clients(), 1, "还没开虚拟连接：链路自己算一个客户端");
        let open = json!({ "scope": 1, "api": 1, "lang": "en" });
        let hello: Hello = serde_json::from_value(link.call(ROOT, 3, "scope.open", open)).unwrap();
        assert_eq!(hello.api, protocol::API);
        let open = json!({ "scope": 2, "api": 1, "lang": "zh-CN" });
        link.call(ROOT, 4, "scope.open", open.clone());
        // 重了的号
        link.fails(ROOT, 5, "scope.open", open);
        assert_eq!(shared.clients(), 2, "链路自己不算客户端");

        // 两个都用 7 号开终端：各回各的
        let term = |key: &str| json!({ "key": key, "cwd": "/repo", "cols": 20, "rows": 4 });
        let a: TermOpened =
            serde_json::from_value(link.call(1, 7, "term.open", term("/a"))).unwrap();
        let b: TermOpened =
            serde_json::from_value(link.call(2, 7, "term.open", term("/b"))).unwrap();
        assert!(a.created && b.created);
        assert_ne!(a.term, b.term);
        let (fake_a, fake_b) = {
            let fakes = fakes.locked();
            (fakes[0].clone(), fakes[1].clone())
        };
        wait_until("两个终端都开始读输出", || {
            fake_a.session.locked().is_some() && fake_b.session.locked().is_some()
        });
        let session_a = fake_a.session.locked().clone().unwrap();
        let session_b = fake_b.session.locked().clone().unwrap();
        session_a.output(b"from-a");
        session_b.output(b"from-b");
        let (response, payload) = link.next(2);
        assert_eq!((response.id, response.chunk), (7, true));
        assert_eq!(payload, b"from-b");
        let (response, payload) = link.next(1);
        assert_eq!((response.id, response.chunk), (7, true));
        assert_eq!(payload, b"from-a");
        link.send(2, 0, "term.input", json!({ "term": b.term }), b"ls\r");
        wait_until("输入写进 b", || *fake_b.written.locked() == b"ls\r");
        assert!(fake_a.written.locked().is_empty());

        // 各订阅各的；链路自己的连接改了，两个都收到
        link.send(
            1,
            8,
            "events.subscribe",
            json!({ "topics": ["state"] }),
            &[],
        );
        link.send(
            2,
            9,
            "events.subscribe",
            json!({ "topics": ["state"] }),
            &[],
        );
        assert_eq!(link.next(1).0.id, 8);
        assert_eq!(link.next(2).0.id, 9);
        let add = json!({ "ops": [{ "op": "add_workspace", "id": "w1", "name": "交付" }] });
        assert_eq!(link.call(ROOT, 6, "state.apply", add)["version"], 1);
        let (pushed, _) = link.next(1);
        assert_eq!((pushed.id, pushed.chunk), (8, true));
        let (pushed, _) = link.next(2);
        assert_eq!((pushed.id, pushed.chunk), (9, true));

        // 各说各的语言
        let error = link.fails(1, 10, "没有这个方法", json!({}));
        assert!(error.message.starts_with("Unknown method"), "{error}");
        let error = link.fails(2, 10, "没有这个方法", json!({}));
        assert!(!error.message.starts_with("Unknown method"), "{error}");

        // 关掉 1 号：它的订阅没了、从终端上断开，终端留着；2 号照常
        link.call(ROOT, 11, "scope.close", json!({ "scope": 1 }));
        assert_eq!(shared.clients(), 1);
        assert_eq!(shared.terms.count(), 2);
        let attached = |term: &str| {
            let list = shared.terms.list();
            list.iter().find(|info| info.term == term).unwrap().attached
        };
        assert_eq!((attached(&a.term), attached(&b.term)), (0, 1));
        let rename = json!({ "ops": [{ "op": "rename_workspace", "id": "w1", "name": "WMS" }] });
        assert_eq!(link.call(ROOT, 12, "state.apply", rename)["version"], 2);
        assert_eq!(link.next(2).0.id, 9);
        session_a.output(b"nobody");
        session_b.output(b"still-b");
        assert_eq!(link.next(2).1, b"still-b");
        // 关了的号上再发：要回话的回「已关闭」，输入丢掉
        link.send(1, 0, "term.input", json!({ "term": a.term }), b"x");
        let error = link.fails(1, 13, "ping", json!({}));
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(fake_a.written.locked().is_empty());
        assert!(link.seen.is_empty(), "{:?}", link.seen);
        // 再关一次：照常回
        link.call(ROOT, 14, "scope.close", json!({ "scope": 1 }));
        // 关了的号可以再开（发起的一端自己保证不重用还开着的）
        link.call(ROOT, 15, "scope.open", json!({ "scope": 1, "api": 1 }));
        assert_eq!(shared.clients(), 2);

        // 链路断了：上面的虚拟连接一起断开，终端还在
        drop(link);
        wait_until("链路断开", || shared.conns.locked().is_empty());
        assert_eq!(shared.terms.count(), 2);
        assert_eq!(attached(&b.term), 0);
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
        // 换的时候带着上传前看到的样子：这期间被改了就不换，传上来的丢掉
        let seen = client.call("fs.stat", at("up/大 文件.bin"));
        let over = |expect: &Value| json!({ "repo": root, "path": "up/大 文件.bin", "overwrite": true, "done": true, "expect": { "mtime": expect["mtime"], "size": expect["size"] } });
        std::fs::write(repo.0.join("up/大 文件.bin"), b"changed meanwhile").unwrap();
        client.send("fs.upload", over(&seen), b"mine");
        let refused = client.next().0.error.unwrap().message;
        assert!(refused.contains("已被修改"), "{refused}");
        assert_eq!(
            std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
            b"changed meanwhile"
        );
        assert_eq!(std::fs::read_dir(repo.0.join("up")).unwrap().count(), 1);
        let now = client.call("fs.stat", at("up/大 文件.bin"));
        client.send("fs.upload", over(&now), b"mine");
        assert!(client.next().0.result.is_some());
        assert_eq!(
            std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
            b"mine"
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
            // 新建时带权限位：建的时候就是这个（映射里程序要的 0600 文件、0700 目录）
            use std::os::unix::fs::PermissionsExt as _;
            let private = json!({ "repo": root, "path": "n/private", "mode": 0o700 });
            client.call("fs.mkdir", private);
            let secret =
                json!({ "repo": root, "path": "n/secret", "size": 0, "new": true, "mode": 0o600 });
            client.call("fs.resize", secret);
            let mode_of = |path: &str| {
                std::fs::metadata(repo.0.join(path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777
            };
            assert_eq!(mode_of("n/private"), 0o700);
            assert_eq!(mode_of("n/secret"), 0o600);
            client.call("fs.remove", at("n/private"));
            client.call("fs.remove", at("n/secret"));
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

    /// 客户端取消 git 时不丢下请求，等这边回话（旧版客户端靠它知道 git 真的退出了）：杀掉以后照常回
    /// 一个结果，退出码是空的。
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
                .locked()
                .values()
                .any(|conn| conn.running.locked().contains_key(&id))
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
        let fake = fakes.locked()[0].clone();
        wait_until("开始读输出", || fake.session.locked().is_some());
        let session = fake.session.locked().clone().unwrap();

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
