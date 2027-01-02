//! 和 kuaid 的连接：所有请求按编号在一条连接上复用。
//!
//! 只连这台电脑上的 kuaid：起它的转接程序（`kuaid --connect`），由它接到常驻进程上，没在跑就拉起来。
//! 别的主机由本机的 kuaid 去连（到一台主机它只有一条 ssh，各个客户端共用）：再开一条到它的连接，握手
//! 时带上主机（[`Connection::connect_host`]），之后这条连接上的消息它都原样转过去。连接断了，开在
//! kuaid 里的终端还在。手机上没有本机的 kuaid：App 自带的 SSH 登录主机，在那条通道里起主机上的转接
//! 程序（[`Connection::connect_external`]）。
//!
//! 线程：一个写线程把请求依次写进转接程序的标准输入；一个读线程读响应，按编号交给等待的 future。

use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Write};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::boot::{MISSING_MARKER, START_MARKER};
use fr_core::events::{Event, Items, StateFeed, Subscribe, Topic};
use fr_core::exe::launch;
use fr_core::moment::Moment;
use fr_core::operation::Operation;
use fr_core::protocol::{
    self, ApiError, Archived, Ask, AskForm, AskHosts, AskKind, Bundle, DaemonStatus, DialFailure,
    DirListing, FilePut, FilePutReply, FsEntry, FsStat, FsWrite, FsWritten, GitResult, Hello,
    HelloAsk, HostEvent, HostForward, HostSecret, HostSecretSet, HostTest, HostTested, HostsInfo,
    Request, Response, SecretKind, SecretStatus, SubRepos, SystemAsk, SystemInfo, TermExit,
    TermInfo, TermMarks, TermOpen, TermOpened, method as m,
};
use fr_core::repo::Snapshot;
use fr_core::ssh::no_window;
use fr_core::store::{Op, Server, Store};
use fr_core::tasks::{
    ModelAsk, ModelList, Run, SessionDir, SessionDirAsk, TaskFile, TaskOp, TrustAsk, TrustState,
};
use futures::FutureExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::{self, BoxFuture};
use serde_json::{Value, json};

use crate::binaries::Binaries;
use crate::plugin::{FormAsk, FormEvent, FormOwner, Work, WorkItem};
use crate::{
    AgentStream, ArchiveStream, Backlog, ChangeStream, GitOutput, GitStream, PromptHost,
    StateStream, StreamItem, TaskStream, TermItem, TermListStream, TermStream, UploadItem,
    UploadSource, UploadStream,
};

/// 转接程序的标准错误留最后这么多，连接失败、断开时拿来提示
const STDERR_TAIL: usize = 4096;
/// 上传文件时一块这么大：每块等 kuaid 回一声再发下一块，进度和中止都按块算
const UPLOAD_CHUNK: usize = 512 * 1024;

/// 和一台电脑上的 kuaid 的连接。丢弃时断开。
pub struct Connection {
    /// 连的是谁：经本机的 kuaid 连的主机（[`Connection::connect_host`]）是主机的 id（别的主机名下
    /// 的是 `sa>sb`）
    pub destination: String,
    pub hello: Hello,
    /// 从开始连到握手完成用的时间（含安装 kuaid）
    pub connect_time: Duration,
    /// 这次连接时装了 kuaid
    pub installed: bool,
    /// 连的是这台电脑上的 kuaid（[`Connection::connect_local`]）
    pub local: bool,
    /// 连接途中用户在弹窗里答的这台主机的密码、口令（见 [`Connection::typed_secret`]）
    typed: TypedSecret,
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    /// 交给写线程的请求；取走（变成 None）就关闭连接
    outgoing: Mutex<Option<Outgoing>>,
    pending: Mutex<HashMap<u64, Pending>>,
    /// 开着的订阅（`events.subscribe`）：再要一份整份时照原样再发（见 [`Inner::renew`]）。锁的先后：
    /// `pending` 在外
    subscribed: Mutex<HashMap<u64, Subscribed>>,
    /// 途中要人填过表单的请求：结束时告诉界面收起来（见 [`crate::init_forms`]）
    forms: Mutex<HashSet<u64>>,
    /// 连的是哪台主机（`hello.machine`）
    machine: Mutex<String>,
    /// 直接连着的这台电脑（见 [`fr_core::program::hosted_here`]）：没经 SSH，也没转到名单里的主机
    here: AtomicBool,
    next_id: AtomicU64,
    alive: AtomicBool,
    link: Arc<Link>,
    stderr: Arc<StderrLog>,
}

/// 一个开着的订阅。
struct Subscribed {
    params: Value,
    /// 又要了一份整份、还没到：之前发出来的改动不作数
    renewing: bool,
}

/// 订阅推来的一条照做、交出去以后。
enum Applied {
    Fine,
    /// 改动读不懂、照做不了（新版的 kuaid 推来这一版不认识的改动）：再要一份整份
    Renew,
    /// 整份也读不了：流以错误结束
    Broken,
}

/// 把还原的结果交给流的那一头；`whole`：这一条是整份。改动没照做成的不交，等再要来的整份。
fn deliver<T>(tx: &mpsc::UnboundedSender<Result<T>>, item: Result<T>, whole: bool) -> Applied {
    let applied = match (&item, whole) {
        (Ok(_), _) => Applied::Fine,
        (Err(_), false) => return Applied::Renew,
        (Err(_), true) => Applied::Broken,
    };
    let _ = tx.unbounded_send(item);
    applied
}

/// 交给写线程的一条请求和它附带的字节
type Outgoing = std::sync::mpsc::Sender<(Request, Vec<u8>)>;

/// 一个请求的回音：结果和附带的字节
type Reply = BoxFuture<'static, Result<(Value, Vec<u8>)>>;

pub(crate) enum Pending {
    Call(oneshot::Sender<Result<(Value, Vec<u8>)>>),
    Stream(mpsc::UnboundedSender<Result<StreamItem>>),
    Watch(mpsc::UnboundedSender<()>),
    /// 终端的输出，和积着还没取走的有多少（见 [`crate::TERM_BACKLOG`]）
    Term(mpsc::UnboundedSender<Result<TermItem>>, Arc<Backlog>),
    /// 订阅 `state`：推来的快照、改动照做，交出整份
    State(mpsc::UnboundedSender<Result<Store>>, Box<StateFeed>),
    /// 订阅 `sessions`：同上，交出整份会话列表
    TermList(mpsc::UnboundedSender<Result<Vec<TermInfo>>>, Items),
    /// 订阅 `archives`：同上，交出整份归档
    Archives(mpsc::UnboundedSender<Result<Vec<Archived>>>, Items),
    /// 订阅 `tasks`：同上，交出整份定时任务；`bool` 是主机以 root 运行（见 [`TaskFile::root`]）
    Tasks(mpsc::UnboundedSender<Result<TaskFile>>, Items, bool),
    /// `chat.watch`：对话会话推来的一批批改动
    Agent(mpsc::UnboundedSender<Result<Vec<fr_core::agent::Event>>>),
    /// `sftp.copy`：传到哪了，最后是结果
    Copy(mpsc::UnboundedSender<Result<crate::CopyItem>>),
    /// `ssh.forward.open`、`host.forward`：开起来了来一个端口，出了错来一个错误。后面是途中替哪几台
    /// 问的话写明是哪一台（`host.forward` 要转的那台、依次经过的跳板机）
    Forward(mpsc::UnboundedSender<Result<u16>>, Names),
    /// `ssh.load`：隔几秒来一份，出了错来一个错误
    Load(mpsc::UnboundedSender<Result<Value>>),
    /// 连主机、测试连接（握手带 `host`、`host.test`）：途中来进度，最后是结果
    Dial(Dial),
    /// 订阅 `repo`：推来的快照、改动照做，交出还原的整份
    Repo(mpsc::UnboundedSender<Result<Snapshot>>, Items),
    /// `operation.wait`：变了来一份，最后是做完的样子
    Operation(mpsc::UnboundedSender<Result<Operation>>),
    /// 插件做一件事：途中的进度，最后是它回的
    Work(mpsc::UnboundedSender<Result<WorkItem>>),
}

/// 等着本机的 kuaid 连主机、测试连接：途中的进度报给谁，它替 ssh 问的话怎么问。
pub(crate) struct Dial {
    done: oneshot::Sender<Result<Value>>,
    on_stage: Option<StageHandler>,
    /// 途中说过正在往主机上装 kuaid
    installing: Arc<AtomicBool>,
    /// 连的是名单里哪台主机，途中替哪几台问的话写明是哪一台
    names: Names,
    /// 用户在弹窗里答的目标主机的密码、口令记在这里
    typed: TypedSecret,
}

impl Dial {
    /// 登录 `server`（kuaid 报的主机 id）时问的话该怎么问：弹窗里写明是哪一台；是目标主机就给记回答
    /// 的地方。
    fn asker(&self, server: Option<&str>) -> (Option<PromptHost>, Option<TypedSecret>) {
        let typed = (server == Some(self.names.target.as_str())).then(|| self.typed.clone());
        (self.names.of(server), typed)
    }
}

/// 连主机、测试连接、转发端口途中替 ssh 问的话是替哪台问的：要连的那台（id、名字），依次经过的
/// 跳板机（id、名字）。
#[derive(Clone, Default)]
pub(crate) struct Names {
    target: String,
    name: Option<String>,
    jumps: Vec<(String, String)>,
}

impl Names {
    /// `server`（kuaid 报的主机 id）是哪台：名字，是不是跳板机。
    fn of(&self, server: Option<&str>) -> Option<PromptHost> {
        let server = server?;
        if server == self.target {
            let name = self.name.clone()?;
            return Some(PromptHost { name, jump: false });
        }
        (self.jumps.iter())
            .find(|(id, _)| id == server)
            .map(|(_, name)| PromptHost {
                name: name.clone(),
                jump: true,
            })
    }
}

/// 连接底下的那一段：这台电脑上 kuaid 的转接程序，或者调用方给的（手机上 App 自带的 SSH，见
/// [`Connection::connect_external`]）。
enum Link {
    Process(Mutex<Child>),
    External(Box<dyn ExternalLink>),
}

impl Link {
    /// 等它结束，返回退出码（被杀掉的、不知道的为空）。
    fn wait(&self) -> Option<i32> {
        match self {
            Link::Process(child) => {
                let waited = child.lock().unwrap().wait();
                waited.ok().and_then(|status| status.code())
            }
            Link::External(link) => link.wait(),
        }
    }

    /// 结束它。只结束它自己：它下面可能挂着它拉起的常驻进程和终端。
    fn kill(&self) {
        match self {
            Link::Process(child) => {
                let _ = child.lock().unwrap().kill();
            }
            Link::External(link) => link.kill(),
        }
    }
}

/// 没连成的也从这里收：Unix 上不等它，它退出后一直留在进程表里（僵尸进程），直到 Kuai 退出。连不上的每 30 秒
/// 重连一次，几天就把进程数用光。收过的再收一次没有影响。
impl Drop for Link {
    fn drop(&mut self) {
        if let Link::Process(_) = self {
            self.kill();
            self.wait();
        }
    }
}

/// 连接底下那一段由调用方提供时，结束它、等它退出的办法。
pub trait ExternalLink: Send + Sync {
    /// 结束它：关掉执行启动脚本的那条通道（或者整条 SSH 连接）。
    fn kill(&self);
    /// 等它结束，返回主机上那条命令的退出码；不知道时为空。
    fn wait(&self) -> Option<i32>;
}

/// 调用方提供的连接底下那一段：在主机上执行启动脚本的那条命令的标准输入、标准输出、标准错误，和
/// 结束、等退出的办法。
pub struct ExternalPipes {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub link: Box<dyn ExternalLink>,
}

/// 那个进程的三根管子，和它本身（结束、等它退出用）。
struct Pipes {
    stdin: Box<dyn Write + Send>,
    stdout: Box<dyn Read + Send>,
    stderr: Box<dyn Read + Send>,
    link: Arc<Link>,
}

/// 起 kuaid 的进程，接上它的标准输入输出。
fn spawn_pipes(mut cmd: Command) -> Result<Pipes> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = launch(&mut cmd).map_err(|err| {
        let program = std::path::Path::new(cmd.get_program());
        anyhow::Error::new(err).context(tf!(
            "无法启动 {to_string_lossy}",
            to_string_lossy = program.to_string_lossy()
        ))
    })?;
    // 三根都要了管子，取得到
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(stderr)) = pipes else {
        bail!(tr("连接失败"));
    };
    Ok(Pipes {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        link: Arc::new(Link::Process(Mutex::new(child))),
    })
}

/// 连接在登录阶段失败了：连不上、登录不了某台跳板机或目标主机，或者跳板机转接不过去。登录上以后
/// 的失败（启动不了 kuaid、握手不成）是别的错误。诊断时用它分清是哪一步（见 [`login_failure`]）。
#[derive(Debug, Clone)]
pub struct LoginFailure {
    pub at: FailedAt,
    /// ssh 的原话（去掉了主机密钥警告四周的那圈 `@`）
    pub ssh: String,
    /// 原因，不带是哪台、ssh 的原话（「登录被拒绝：…」「连接超时」）；跳板机转接不过去的是整句
    pub reason: String,
    /// 给人看的整句（含 ssh 的原话）
    message: String,
    /// ssh 说登录被拒绝（Permission denied）：密钥、密码不对，或者用户取消了输入
    denied: bool,
}

/// 登录阶段的哪一步失败了。
pub use fr_core::protocol::FailedAt;

impl LoginFailure {
    /// 本机的 kuaid 连主机、测试连接没成的错误：在登录阶段的（带着 [`DialFailure`]）换成这个，
    /// 别的原样。
    fn of(err: anyhow::Error) -> anyhow::Error {
        let Some(failure) = DialFailure::of(&err) else {
            return err;
        };
        LoginFailure {
            at: failure.at,
            ssh: failure.ssh,
            reason: failure.reason,
            message: format!("{err:#}"),
            denied: failure.denied,
        }
        .into()
    }

    /// ssh 说登录被拒绝（Permission denied）：密钥、密码不对，或者用户取消了输入。连不上、超时
    /// 不算。
    pub fn denied(&self) -> bool {
        self.denied
    }

    /// 要人来处理：登录被拒绝、主机密钥变了或者还没信任。过一会儿自己再试也是一样，登录被拒绝的
    /// 一直试还会被服务器当成在猜密码。连不上、超时、名字解析不了（多半是断网）不算。
    pub fn needs_user(&self) -> bool {
        self.denied
            || self.ssh.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || self.ssh.contains("Host key verification failed")
    }
}

impl std::fmt::Display for LoginFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LoginFailure {}

/// 连接失败的错误是不是在登录阶段，是的话在哪一步。不是的（返回 None）是登录上以后出的错。
pub fn login_failure(err: &anyhow::Error) -> Option<&LoginFailure> {
    err.downcast_ref::<LoginFailure>()
}

/// 连主机途中用户在弹窗里答的目标主机的密码或口令（哪一种、内容）。只在内存里：连上以后拿来问要
/// 不要保存（见 [`Connection::typed_secret`]）。
pub type TypedSecret = Arc<Mutex<Option<(crate::PromptKind, String)>>>;

/// 报告连接进度的函数，见 [`HostOptions::on_stage`]。
pub type StageHandler = Arc<dyn Fn(usize) + Send + Sync>;

/// 经本机的 kuaid 连名单里的主机、测试连接时的选项（见 [`Connection::connect_host`]）。
#[derive(Clone, Default)]
pub struct HostOptions {
    /// 要密码、口令、确认主机密钥时不问人，存着的答不了就算连不上（启动时自动连接、后台重连）
    pub quiet: bool,
    /// 经跳板机时报告走到哪了：参数是已经登录上的台数（跳板机按顺序算，最后是目标主机）。在后台
    /// 线程里调用
    pub on_stage: Option<StageHandler>,
    /// 要连的那台的名字、依次经过的跳板机的 id 和名字：它们要密码时弹窗里写明是哪一台
    pub name: Option<String>,
    pub jumps: Vec<(String, String)>,
    /// 随带的各平台 kuaid：主机上没有这一版时装它。空着用 [`bundle`] 找到的
    pub bundle: Option<Bundle>,
    /// 不用本机 kuaid 现成的那条 ssh：断开重拨（共用它的别的前端跟着断开，各自再连）。人点「重新
    /// 连接」时用
    pub redial: bool,
    /// 主机的常驻进程被关闭了也拉起来：人点了「启动」
    pub start: bool,
}

/// 测试连接时目标主机的密码、口令用哪个（见 [`Connection::host_test`]）。
#[derive(Clone, PartialEq, Eq)]
pub enum TestSecret {
    /// 本机 kuaid 知道的：这次运行里输入过的，没有就是存着的；都没有就问
    Known,
    /// 表单里填了、还没存的这一个
    Given(String),
    /// 知道的也不用（表单里点了「清除」还没保存），要用时问
    Ask,
}

/// 请本机的 kuaid 连主机、测试连接没成，毛病在本机这一段：随带的 kuaid 找不到，本机的 kuaid 装不上、
/// 起不来、连不上，或者等结果的时候和它的连接断了。主机那头没事，过一会儿再试可能就好了（见
/// [`local_trouble`]）。
#[derive(Debug)]
pub struct LocalTrouble(String);

/// 本机的常驻进程被关闭了，下一次连它时说不说「启动」（见 [`Connection::start_local`]）。这个进程头一次连
/// 的说：打开 Kuai 就是要用它。
static START_LOCAL: AtomicBool = AtomicBool::new(true);

impl LocalTrouble {
    /// 本机的 kuaid 用不了（找不到、装不上、起不来）。
    fn unusable(err: anyhow::Error) -> anyhow::Error {
        LocalTrouble(tf!("本机 kuaid 无法使用：{err}", err = format!("{err:#}"))).into()
    }

    /// 等结果的时候和本机 kuaid 的连接断了（`err` 是断开的原因）。
    fn lost(err: anyhow::Error) -> anyhow::Error {
        LocalTrouble(format!("{err:#}")).into()
    }
}

impl std::fmt::Display for LocalTrouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalTrouble {}

/// 连主机、测试连接的错误是不是出在本机这一段（[`LocalTrouble`]）。
pub fn local_trouble(err: &anyhow::Error) -> bool {
    err.downcast_ref::<LocalTrouble>().is_some()
}

/// 这个客户端随带的各平台 kuaid；找不到随带的是 None（本机的 kuaid 只装得了和它同系统同架构的主机）。
pub fn bundle() -> Option<Bundle> {
    Binaries::find().ok().map(|binaries| binaries.bundle())
}

type Shared<T> = future::Shared<BoxFuture<'static, Result<T, Unready>>>;
type Connecting = Shared<Arc<Connection>>;

/// 共用的那条没连上的原因，各个来要的都拿一份。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unready {
    text: String,
    /// 本机的常驻进程被关闭了（[`ApiError::closed`]）
    closed: bool,
}

impl Unready {
    fn new(text: impl Into<String>) -> Unready {
        Unready {
            text: text.into(),
            closed: false,
        }
    }

    fn of(err: &anyhow::Error) -> Unready {
        Unready {
            text: format!("{err:#}"),
            closed: ApiError::closed_in(err),
        }
    }

    fn into_error(self) -> anyhow::Error {
        match self.closed {
            true => ApiError::closed().into(),
            false => anyhow!(self.text),
        }
    }
}

/// 共用的那条本机连接（[`Connection::shared_local`]）：正在连、连上了的
static SHARED_LOCAL: Mutex<Option<Connecting>> = Mutex::new(None);

/// 连出了什么结果，还在连的是 None。不用 `peek`：它只认得有人等到过的。来要的取消了、没等到，连接的线程
/// 做完了 `peek` 也当成还在连，下一个来要的就拿到那次早就失败的结果。
fn settled<T: Clone>(connecting: &Shared<T>) -> Option<Result<T, Unready>> {
    connecting.clone().now_or_never()
}

impl Connection {
    /// 直接启动一个 kuaid 进程（测试用，比如本机的 `kuaid --stdio`）。
    pub fn spawn_stdio(cmd: Command) -> Result<Connection> {
        let started = Instant::now();
        let (inner, hello) = start(spawn_pipes(cmd)?, None)?;
        Ok(Connection {
            destination: tr("本机 kuaid").into(),
            hello,
            connect_time: started.elapsed(),
            installed: false,
            local: true,
            typed: TypedSecret::default(),
            inner,
        })
    }

    /// 连接底下那一段由调用方提供（手机：App 自带的 SSH 登录主机以后开的 exec 通道）。`open` 拿到要在
    /// 主机上执行的启动脚本，返回执行它的那一段；之后的握手、请求复用、终端都和别的连接一样。
    /// `destination` 是给人看的主机名（报错里用）。
    ///
    /// `script` 经主机上的固定入口启动转接程序（[`fr_core::boot::entry_script_for`]、Windows 主机是
    /// [`fr_core::boot::windows_entry_script_for`]；手机连的总是正式版），始终是常驻进程在跑的那一版：
    /// 不上传、不升级也不降级，没有就报错，由电脑上的 Kuai 去装。会阻塞，放在后台线程里调用。
    pub fn connect_external(
        destination: &str,
        script: &str,
        open: impl FnOnce(&str) -> Result<ExternalPipes>,
    ) -> Result<Connection> {
        let started = Instant::now();
        let external = open(script)?;
        let pipes = Pipes {
            stdin: external.stdin,
            stdout: external.stdout,
            stderr: external.stderr,
            link: Arc::new(Link::External(external.link)),
        };
        let (inner, hello) = start(pipes, Some(destination))?;
        Ok(Connection {
            destination: destination.to_string(),
            hello,
            connect_time: started.elapsed(),
            installed: false,
            local: false,
            typed: TypedSecret::default(),
            inner,
        })
    }

    /// 连这台电脑上的 kuaid：本机仓库的终端开在它里面，Kuai 退出、更新以后终端还在，从别的电脑经
    /// ssh 连上来看到的也是同一批终端。没装（或者不是这一版）就先从 Kuai 带的那份装到 `~/.kuai`
    /// 下；常驻进程没在跑由转接程序拉起。会阻塞，放在后台线程里调用。
    pub fn connect_local() -> Result<Connection> {
        Self::local(&Binaries::find()?)
    }

    /// 本机的常驻进程被关闭了：下一次连它（[`Self::shared_local`]、[`Self::connect_local`]）时拉起来。
    pub fn start_local() {
        START_LOCAL.store(true, Ordering::Release);
    }

    /// [`Self::start_local`] 说过、还没连过。
    pub fn local_starting() -> bool {
        START_LOCAL.load(Ordering::Acquire)
    }

    /// 这个进程共用的一条到本机 kuaid 的连接：本机仓库的读（`repo.*`）经它，Kuai 的本机终端、
    /// 仓库列表也用它。头一次要时连（[`Self::connect_local`]，在自己的线程里），断了、没连上的下次要
    /// 时重连；正在连的沿用。
    pub fn shared_local() -> BoxFuture<'static, Result<Arc<Connection>>> {
        let connecting = {
            let mut slot = SHARED_LOCAL.lock().unwrap();
            let usable = (slot.as_ref()).filter(|connecting| match settled(connecting) {
                None => true,
                Some(Ok(conn)) => conn.is_alive(),
                Some(Err(_)) => false,
            });
            match usable {
                Some(connecting) => connecting.clone(),
                None => {
                    let (tx, rx) = oneshot::channel();
                    let connect = move || {
                        let conn = Connection::connect_local();
                        let _ = tx.send(conn.map(Arc::new).map_err(|err| Unready::of(&err)));
                    };
                    let spawned = std::thread::Builder::new()
                        .name("kuai-local".into())
                        .spawn(connect);
                    let connecting = async move {
                        spawned.map_err(|err| Unready::new(err.to_string()))?;
                        (rx.await).unwrap_or_else(|_| Err(Unready::new(tr("主机连接已断开"))))
                    }
                    .boxed()
                    .shared();
                    *slot = Some(connecting.clone());
                    connecting
                }
            }
        };
        async move { connecting.await.map_err(Unready::into_error) }.boxed()
    }

    /// 共用的那条本机连接（[`Self::shared_local`]）：已经连上、还连着的；没有是 None（不去连）。
    pub fn shared_local_ready() -> Option<Arc<Connection>> {
        let slot = SHARED_LOCAL.lock().unwrap();
        match settled(slot.as_ref()?) {
            Some(Ok(conn)) if conn.is_alive() => Some(conn),
            _ => None,
        }
    }

    /// 共用的那条正在连，还没出结果。
    pub fn local_connecting() -> bool {
        let slot = SHARED_LOCAL.lock().unwrap();
        slot.as_ref().is_some_and(|one| settled(one).is_none())
    }

    /// [`Self::connect_local`]，用找好的随带的 kuaid。
    fn local(binaries: &Binaries) -> Result<Connection> {
        let started = Instant::now();
        let (exe, installed) = install_local(binaries)?;
        let mut cmd = Command::new(&exe);
        cmd.arg("--connect");
        if START_LOCAL.swap(false, Ordering::AcqRel) {
            cmd.arg("--start");
        }
        let mut conn = Self::spawn_stdio(cmd)?;
        conn.installed = installed;
        conn.connect_time = started.elapsed();
        Ok(conn)
    }

    /// 连名单里的主机 `host`（本机 kuaid 的 `Store::servers` 里的 id）：再开一条到本机 kuaid 的
    /// 连接，请它通到那台主机。到一台主机的 ssh 由本机的 kuaid 起、各个客户端共用；主机上没有这一版
    /// kuaid 由它装；登录要密码、口令、确认主机密钥时照旧在这边问。连上以后和直接连的一样用。
    ///
    /// 丢弃返回的 future 就不连了。头一段（起转接程序）会阻塞一下，放在后台线程里跑。
    pub fn connect_host(
        host: &str,
        mut options: HostOptions,
    ) -> BoxFuture<'static, Result<Connection>> {
        let host = host.to_string();
        async move {
            let started = Instant::now();
            let binaries = Binaries::find().map_err(LocalTrouble::unusable)?;
            options.bundle.get_or_insert_with(|| binaries.bundle());
            let local = Self::local(&binaries).map_err(LocalTrouble::unusable)?;
            let mut conn = local.onward(&host, options).await?;
            conn.connect_time = started.elapsed();
            Ok(conn)
        }
        .boxed()
    }

    /// 把这条刚连上本机 kuaid 的连接通到它名单里的主机 `host`（[`Self::connect_host`] 的后一段）：
    /// 再握一次手、带上 `host`，结果是那台主机的握手结果，之后这条连接上的请求都到那台主机。
    /// 丢弃返回的 future 就不连了，连接跟着断开。
    pub fn onward(
        mut self,
        host: &str,
        options: HostOptions,
    ) -> BoxFuture<'static, Result<Connection>> {
        let ask = HelloAsk {
            api: protocol::API,
            client: fr_core::offers::Client::hello(),
            lang: fr_core::i18n::lang().code().into(),
            host: host.to_string(),
            quiet: options.quiet,
            redial: options.redial,
            start: options.start,
            bundle: options.bundle.clone(),
            ..Default::default()
        };
        let began = Instant::now();
        let installing = Arc::new(AtomicBool::new(false));
        let typed = TypedSecret::default();
        let joined = self.inner.dial(
            (m::HELLO, json!(ask)),
            host,
            &options,
            (installing.clone(), typed.clone()),
        );
        let host = host.to_string();
        async move {
            let hello = joined.await?;
            self.hello = serde_json::from_value(hello).context(tr("常驻进程握手响应格式错误"))?;
            self.inner.here.store(false, Ordering::Release);
            *self.inner.machine.lock().unwrap() = self.hello.machine.clone();
            self.inner.note_programs(&self.hello.programs);
            self.destination = host;
            self.local = false;
            self.installed = installing.load(Ordering::Relaxed);
            self.typed = typed;
            self.connect_time += began.elapsed();
            Ok(self)
        }
        .boxed()
    }

    /// 测试连接：请这台电脑的 kuaid 照 `server` 这份设置（还没存的，或者名单里改了没存的）登录
    /// 一次，看主机的系统、git、这一版的 kuaid 装了没有。不装、不启动 kuaid，名单不动。`secret`：
    /// 密码、口令用哪个（见 [`TestSecret`]）。途中的提问、进度、登录不了的错误同
    /// [`Self::connect_host`]；丢弃返回的 future 就停下。
    pub fn host_test(
        &self,
        server: &Server,
        secret: &TestSecret,
        options: &HostOptions,
    ) -> BoxFuture<'static, Result<HostTested>> {
        let test = HostTest {
            server: server.clone(),
            secret: match secret {
                TestSecret::Given(secret) => Some(secret.clone()),
                TestSecret::Known | TestSecret::Ask => None,
            },
            no_saved: *secret == TestSecret::Ask,
            bundle: options.bundle.clone().or_else(bundle),
        };
        let tested = self.inner.dial(
            (m::HOST_TEST, json!(test)),
            &server.id,
            options,
            Default::default(),
        );
        async move { parsed(tested.await?) }.boxed()
    }

    /// 存下名单里的主机 `host` 登录用的密码或私钥口令（已有就换掉）：存在这台电脑上。
    /// `kind` 给了就和主机现在的登录方式核对，对不上不存。返回存完的情况。
    pub fn host_secret_set(
        &self,
        host: &str,
        secret: &str,
        kind: Option<SecretKind>,
    ) -> BoxFuture<'static, Result<SecretStatus>> {
        self.host_secret_put(HostSecretSet {
            host: host.to_string(),
            secret: secret.to_string(),
            kind,
            binding: None,
            keep_usable: false,
        })
    }

    /// 同 [`Self::host_secret_set`]，各项都能给（填的时候的登录、已有能用的不换，见 [`HostSecretSet`]）。
    pub fn host_secret_put(&self, set: HostSecretSet) -> BoxFuture<'static, Result<SecretStatus>> {
        self.host_secret(m::HOST_SECRET_SET, json!(set))
    }

    /// 删掉主机 `host` 存着的密码、口令（这次运行里输入过的也不留）。
    pub fn host_secret_delete(&self, host: &str) -> BoxFuture<'static, Result<SecretStatus>> {
        self.host_secret(m::HOST_SECRET_DELETE, json!({ "host": host }))
    }

    /// 主机 `host` 的密码、口令存没存、连接时用不用得上。
    pub fn host_secret_status(&self, host: &str) -> BoxFuture<'static, Result<SecretStatus>> {
        self.host_secret(m::HOST_SECRET_STATUS, json!({ "host": host }))
    }

    /// 对面这台自己的远程桌面开没开、在哪个端口（`desktop.info`）。
    pub fn desktop_info(&self) -> BoxFuture<'static, Result<fr_core::rdp::DesktopInfo>> {
        let call = self.call(m::DESKTOP_INFO, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 同 [`Self::host_secret_status`]，带上从哪个密钥来源取（存的是引用时）。
    pub fn host_secret_saved(&self, host: &str) -> BoxFuture<'static, Result<HostSecret>> {
        let call = self.call(m::HOST_SECRET_STATUS, json!({ "host": host }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    fn host_secret(&self, method: &str, params: Value) -> BoxFuture<'static, Result<SecretStatus>> {
        let call = self.call(method, params, Vec::new());
        async move { Ok(parsed::<HostSecret>(call.await?.0)?.status) }.boxed()
    }

    /// 连接途中用户在弹窗里答的这台主机的密码或私钥口令（哪一种、内容）：存着的答得上就不会问，
    /// 答过就是没存或者存的不对。只在内存里，连上以后拿来问要不要保存。
    pub fn typed_secret(&self) -> Option<(crate::PromptKind, String)> {
        self.typed.lock().unwrap().clone()
    }

    /// 这台电脑上的 kuaid 常驻进程多半在跑（它在跑的时候留着这个文件：Windows 上是记着它那一版的
    /// `current`，Linux 上是 `kuaid.sock`）：里面可能有留着的终端。只是看一眼，不拉起它。
    pub fn local_daemon_running() -> bool {
        let run = local_kuai_root().join("run");
        match cfg!(windows) {
            true => run.join("current").is_file(),
            false => run.join("kuaid.sock").exists(),
        }
    }

    /// 连接还在不在。断开后所有调用都会失败，要重新连接。
    pub fn is_alive(&self) -> bool {
        self.inner.alive.load(Ordering::Acquire)
    }

    /// 主动断开：别处还拿着它也一样（改了主机地址、登录方式，拿着它的地方要按新的重连）。等待中的
    /// 请求、订阅、终端都以 `reason` 结束，之后的请求在发的时候就失败；转接程序在后台结束。
    pub fn close(&self, reason: String) {
        if !self.is_alive() {
            return;
        }
        self.inner.fail_all(reason);
        let inner = self.inner.clone();
        let reap = move || {
            inner.link.kill();
            let _ = inner.link.wait();
        };
        let spawned = std::thread::Builder::new()
            .name("fr-ssh-reaper".into())
            .spawn(reap.clone());
        if spawned.is_err() {
            reap();
        }
    }

    /// 这台电脑保存的仓库列表和工作区。
    pub fn state_get(&self) -> BoxFuture<'static, Result<Store>> {
        let call = self.call(m::STATE_GET, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 订阅这台电脑保存的仓库列表和工作区：先给现在的整份，之后每次有改动（哪台电脑改的都算）
    /// 给一份新的。连接断了，流以一个错误结束。
    pub fn state_watch(&self) -> StateStream {
        let (tx, rx) = mpsc::unbounded();
        let pending = Pending::State(
            tx.clone(),
            Box::new(StateFeed::new(self.hello.os == "windows")),
        );
        let _cancel = self.subscribe(Topic::State, pending, move |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        StateStream { rx, _cancel }
    }

    /// 依次执行这串改动，返回改完的整份。有一个做不了就都不算。
    pub fn state_apply(&self, ops: Vec<Op>) -> BoxFuture<'static, Result<Store>> {
        let call = self.call(m::STATE_APPLY, json!({ "ops": ops }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 订阅这台主机上的定时任务：先给现在的整份（带着主机现在的钟），之后每次有改动
    /// （改了任务、开始或结束一次运行、运行中的会话有了新的输出）给一份新的。连接断了，流以一个错误结束。
    pub fn task_watch(&self) -> TaskStream {
        let (tx, rx) = mpsc::unbounded();
        let pending = Pending::Tasks(tx.clone(), Items::default(), self.hello.root);
        let _cancel = self.subscribe(Topic::Tasks, pending, move |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        TaskStream { rx, _cancel }
    }

    /// 依次执行这串对定时任务的改动，返回改完的整份。有一个做不了就都不算。
    pub fn task_apply(&self, ops: Vec<TaskOp>) -> BoxFuture<'static, Result<TaskFile>> {
        let call = self.call(m::TASK_APPLY, json!({ "ops": ops }), Vec::new());
        let root = self.hello.root;
        async move {
            let file: TaskFile = parsed(call.await?.0)?;
            Ok(TaskFile { root, ..file })
        }
        .boxed()
    }

    /// 立即运行一次。跳过、启动失败也返回这次的记录（`outcome` 写着），不算出错；代理没就绪时
    /// 返回在等代理的那一条，之后的结果随订阅推来。
    pub fn task_run(&self, id: &str) -> BoxFuture<'static, Result<Run>> {
        let call = self.call(m::TASK_RUN, json!({ "id": id }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 一次运行里第 `index` 步的输出（`run.steps` 里从 0 数）。
    pub fn task_step(
        &self,
        run: &str,
        index: u32,
    ) -> BoxFuture<'static, Result<fr_core::steps::StepOutput>> {
        let params = json!({ "run": run, "index": index });
        let call = self.call(m::TASK_STEP, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 重试运行后失败的那一步，接着做后面的。
    pub fn task_redo(&self, run: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::TASK_REDO, json!({ "run": run }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 停下这次运行、运行前后的步骤、等着的重试；在等代理的那次不再等（记成「已跳过」）。
    pub fn task_cancel(&self, run: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::TASK_CANCEL, json!({ "run": run }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 会话不再等代理：终端里要输入的命令不输入；新建的对话算没起来，第一句话留在对话里。
    pub fn cancel_launch(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SESSION_CANCEL_LAUNCH, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 这台的 kuaid 有这项新功能（握手时报的 [`Hello::capabilities`]）。
    pub fn can(&self, capability: &str) -> bool {
        self.hello
            .capabilities
            .iter()
            .any(|have| have == capability)
    }

    /// 一次运行结束时存下的画面：还原屏幕用的输出。
    pub fn task_screen(&self, run: &str) -> BoxFuture<'static, Result<Vec<u8>>> {
        let call = self.call(m::TASK_SCREEN, json!({ "run": run }), Vec::new());
        async move { Ok(call.await?.1) }.boxed()
    }

    /// 休眠的终端里那个 AI 程序的对话：程序自己存的（Claude Code、Codex）。`ask.id` 是终端的编号，
    /// `ask.before` 为 0 取最后一页。
    pub fn term_transcript(
        &self,
        ask: &fr_core::agent::HistoryAsk,
    ) -> BoxFuture<'static, Result<fr_core::agent::History>> {
        let call = self.call(m::TERM_TRANSCRIPT, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 搜这台主机上各家程序存着的对话，一次一页（见 [`fr_core::talk_search`]）。
    pub fn session_search(
        &self,
        ask: &fr_core::talk_search::Ask,
    ) -> BoxFuture<'static, Result<fr_core::talk_search::Found>> {
        let call = self.call(fr_core::talk_search::METHOD, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 一家程序有过的对话，一次一页（「恢复会话」）。
    pub fn session_past(
        &self,
        ask: &fr_core::talk_search::PastAsk,
    ) -> BoxFuture<'static, Result<fr_core::talk_search::Found>> {
        let call = self.call(fr_core::talk_search::PAST, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 会话 `id` 的上下文用在了哪些地方（[`fr_core::agent::Info::parts`] 说有的才问得到）。
    pub fn chat_context(&self, id: &str) -> BoxFuture<'static, Result<fr_core::mods::Usage>> {
        let call = self.call(fr_core::mods::CONTEXT, json!({ "id": id }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 程序的 mod 开着的面板 `key` 现在的画面。
    pub fn chat_pane(
        &self,
        id: &str,
        key: &str,
    ) -> BoxFuture<'static, Result<fr_core::mods::PaneView>> {
        let call = self.call(
            fr_core::mods::PANE,
            json!({ "id": id, "key": key }),
            Vec::new(),
        );
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 关掉它。
    pub fn chat_pane_close(&self, id: &str, key: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(
            fr_core::mods::PANE_CLOSE,
            json!({ "id": id, "key": key }),
            Vec::new(),
        );
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 会话的程序读哪几份指令、记忆在哪、连着哪些 MCP 服务。
    pub fn chat_about(&self, id: &str) -> BoxFuture<'static, Result<fr_core::about::About>> {
        let call = self.call(fr_core::about::ABOUT, json!({ "id": id }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 程序记下的各条。
    pub fn chat_memory(&self, id: &str) -> BoxFuture<'static, Result<fr_core::about::Memories>> {
        let call = self.call(fr_core::about::MEMORY, json!({ "id": id }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 删一条记忆。
    pub fn chat_memory_delete(&self, id: &str, file: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(
            fr_core::about::MEMORY_DELETE,
            json!({ "id": id, "file": file }),
            Vec::new(),
        );
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 重新连接 MCP 服务 `name`。
    pub fn chat_reconnect(&self, id: &str, name: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(
            fr_core::about::RECONNECT,
            json!({ "id": id, "name": name }),
            Vec::new(),
        );
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 一个对话里更早的有几处（「在此对话中搜索」）。
    pub fn chat_find(
        &self,
        ask: &fr_core::talk_search::FindAsk,
    ) -> BoxFuture<'static, Result<fr_core::talk_search::Finds>> {
        let call = self.call(m::CHAT_FIND, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 只读地看一个不在 Kuai 里开着、也没归档的对话，一次一页。
    pub fn chat_read(
        &self,
        ask: &fr_core::talk_search::ReadAsk,
    ) -> BoxFuture<'static, Result<fr_core::agent::History>> {
        let call = self.call(m::CHAT_READ, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 会话 `id` 里写过、提到的文件和网址（主机上确实在的，新的在前，见 [`fr_core::mentions`]）。
    pub fn session_mentions(
        &self,
        id: &str,
    ) -> BoxFuture<'static, Result<fr_core::mentions::Mentions>> {
        let ask = fr_core::mentions::MentionsAsk { id: id.to_string() };
        let call = self.call(m::SESSION_MENTIONS, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 「继续对话」：开对话会话接着这次运行的程序会话，返回会话编号。
    pub fn task_continue(&self, run: &str) -> BoxFuture<'static, Result<String>> {
        let call = self.call(m::TASK_CONTINUE, json!({ "run": run }), Vec::new());
        async move {
            let (result, _) = call.await?;
            Ok(result["id"].as_str().unwrap_or_default().to_string())
        }
        .boxed()
    }

    /// 所选程序在这台主机上能用的模型。读不到回错误。
    pub fn task_models(&self, ask: &ModelAsk) -> BoxFuture<'static, Result<ModelList>> {
        let call = self.call(m::MODELS_LIST, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 所选程序信任了任务运行的目录没有；`grant` 时替它信任。
    pub fn task_trust(&self, ask: &TrustAsk) -> BoxFuture<'static, Result<TrustState>> {
        let method = if ask.grant {
            m::TRUST_GRANT
        } else {
            m::TRUST_GET
        };
        let call = self.call(method, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 给一个不绑仓库的会话新建目录。
    pub fn session_dir(&self, ask: &SessionDirAsk) -> BoxFuture<'static, Result<SessionDir>> {
        let call = self.call(m::SESSION_DIR, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 这台能不能添加手机（`pair.check`）。
    pub fn pair_check(&self) -> BoxFuture<'static, Result<fr_core::pair::Check>> {
        let call = self.call(m::PAIR_CHECK, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 添加手机：登记临时密钥（`pair.start`，见 [`fr_core::pair`]）。
    pub fn pair_start(
        &self,
        start: &fr_core::pair::Start,
    ) -> BoxFuture<'static, Result<fr_core::pair::Ticket>> {
        let call = self.call(m::PAIR_START, json!(start), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 这台上的配对到哪一步了（`pair.list`）。
    pub fn pair_list(&self) -> BoxFuture<'static, Result<Vec<fr_core::pair::State>>> {
        let call = self.call(m::PAIR_LIST, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 允许、拒绝手机（`pair.answer`）。
    pub fn pair_answer(&self, id: &str, allow: bool) -> BoxFuture<'static, Result<()>> {
        let answer = fr_core::pair::Answer {
            id: id.to_string(),
            allow,
        };
        let call = self.call(m::PAIR_ANSWER, json!(answer), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 作废一次配对（`pair.cancel`）。
    pub fn pair_cancel(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::PAIR_CANCEL, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 从这台试连 `主机:端口` 的 SSH（`pair.probe`，跳板机用）。
    pub fn pair_probe(&self, address: &str) -> BoxFuture<'static, Result<fr_core::pair::Probed>> {
        let probe = fr_core::pair::Probe {
            address: address.to_string(),
        };
        let call = self.call(m::PAIR_PROBE, json!(probe), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 这台上登记的手机（`phone.list`）。
    pub fn phone_list(&self) -> BoxFuture<'static, Result<Vec<fr_core::pair::Phone>>> {
        let call = self.call(m::PHONE_LIST, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 移除手机的公钥（`phone.remove`）。要以管理员身份办的，回答里带着要运行的（再用
    /// [`Self::pair_wait`] 等它）。
    pub fn phone_remove(&self, key: &str) -> BoxFuture<'static, Result<fr_core::pair::Removed>> {
        let remove = fr_core::pair::Remove {
            key: key.to_string(),
        };
        let call = self.call(m::PHONE_REMOVE, json!(remove), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 等以管理员身份代写公钥的那件办完（`pair.wait`）；`cancel` 是在 UAC 里取消了。
    pub fn pair_wait(&self, token: &str, cancel: bool) -> BoxFuture<'static, Result<()>> {
        let wait = fr_core::pair::Wait {
            token: token.to_string(),
            cancel,
        };
        let call = self.call(m::PAIR_WAIT, json!(wait), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 远程页的主机 `ask.host` 当手机的跳板机（`ssh.pair.*`、`ssh.phone.*`，见
    /// [`fr_core::pair::SshJump`]）：这台登录上去读写它的 `authorized_keys`。
    fn ssh_jump(
        &self,
        method: &'static str,
        ask: fr_core::pair::SshJump,
    ) -> BoxFuture<'static, Result<Value>> {
        let call = self.call(method, json!(ask), Vec::new());
        async move { Ok(call.await?.0) }.boxed()
    }

    /// SSH 主机 `host` 能不能当跳板机（`ssh.pair.check`）。
    pub fn ssh_pair_check(&self, host: &str) -> BoxFuture<'static, Result<fr_core::pair::Check>> {
        let call = self.ssh_jump(m::SSH_PAIR_CHECK, jump_ask(host));
        async move { parsed(call.await?) }.boxed()
    }

    /// 在 SSH 主机 `host` 上登记临时密钥（`ssh.pair.start`）。
    pub fn ssh_pair_start(
        &self,
        host: &str,
        start: &fr_core::pair::Start,
    ) -> BoxFuture<'static, Result<fr_core::pair::Ticket>> {
        let ask = fr_core::pair::SshJump {
            start: Some(start.clone()),
            ..jump_ask(host)
        };
        let call = self.ssh_jump(m::SSH_PAIR_START, ask);
        async move { parsed(call.await?) }.boxed()
    }

    /// 在 SSH 主机 `host` 上写进手机的公钥（只许转发到 `forward`），删掉临时密钥 `id`
    /// （`ssh.pair.allow`）。
    pub fn ssh_pair_allow(
        &self,
        host: &str,
        id: &str,
        (key, name): (&str, &str),
        forward: &[String],
    ) -> BoxFuture<'static, Result<()>> {
        let ask = fr_core::pair::SshJump {
            id: id.to_string(),
            key: key.to_string(),
            name: name.to_string(),
            forward: forward.to_vec(),
            ..jump_ask(host)
        };
        let call = self.ssh_jump(m::SSH_PAIR_ALLOW, ask);
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 删掉 SSH 主机 `host` 上的临时密钥 `id`（`ssh.pair.cancel`）。
    pub fn ssh_pair_cancel(&self, host: &str, id: &str) -> BoxFuture<'static, Result<()>> {
        let ask = fr_core::pair::SshJump {
            id: id.to_string(),
            ..jump_ask(host)
        };
        let call = self.ssh_jump(m::SSH_PAIR_CANCEL, ask);
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 经 SSH 主机 `host` 试连 `主机:端口` 的 SSH（`ssh.pair.probe`）。
    pub fn ssh_pair_probe(
        &self,
        host: &str,
        address: &str,
    ) -> BoxFuture<'static, Result<fr_core::pair::Probed>> {
        let ask = fr_core::pair::SshJump {
            address: address.to_string(),
            ..jump_ask(host)
        };
        let call = self.ssh_jump(m::SSH_PAIR_PROBE, ask);
        async move { parsed(call.await?) }.boxed()
    }

    /// SSH 主机 `host` 上登记的手机（`ssh.phone.list`，不问密码）。
    pub fn ssh_phone_list(
        &self,
        host: &str,
    ) -> BoxFuture<'static, Result<Vec<fr_core::pair::Phone>>> {
        let call = self.ssh_jump(m::SSH_PHONE_LIST, jump_ask(host));
        async move { parsed(call.await?) }.boxed()
    }

    /// 删掉 SSH 主机 `host` 上手机的公钥（`ssh.phone.remove`）。
    pub fn ssh_phone_remove(&self, host: &str, key: &str) -> BoxFuture<'static, Result<()>> {
        let ask = fr_core::pair::SshJump {
            key: key.to_string(),
            ..jump_ask(host)
        };
        let call = self.ssh_jump(m::SSH_PHONE_REMOVE, ask);
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// kuai 技能：此主机上的程序读技能的目录、装没装（`skill.list`）。
    pub fn skill_list(&self) -> BoxFuture<'static, Result<fr_core::skill::SkillList>> {
        let call = self.call(m::SKILL_LIST, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 装 kuai 技能（`skill.install`）：装到技能目录或预设读的目录，已装的换成这一版。
    pub fn skill_install(
        &self,
        ask: &fr_core::skill::InstallAsk,
    ) -> BoxFuture<'static, Result<fr_core::skill::SkillDir>> {
        let call = self.call(m::SKILL_INSTALL, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 插件（`plugin.*`，能力 `plugins`，见 [`fr_core::plugins`]）：`method` 是 `plugin.list` 这样的方法名，
    /// 改动的几个回的也是改完以后的整份。
    pub fn plugins(
        &self,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<fr_core::plugins::Plugins>> {
        let call = self.call(method, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 通知渠道（`notify.*`，能力 `notify`，见 [`fr_core::notice`]）：都回改完以后的整份。
    pub fn notify(
        &self,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<fr_core::notice::Board>> {
        let call = self.call(method, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// MCP 服务（`mcp.*`，见 [`fr_core::mcp`]）、技能（`skills.*`）、来源（`source.*`）：回什么各处自己说，改动多半回改完
    /// 以后的整份（[`fr_core::mcp::Board`] 这类）。
    pub fn mcp<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<T>> {
        let call = self.call(method, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 有哪些触发器、哪些任务的没生效（`task.triggers`，能力 `notify`）。
    pub fn task_triggers(&self) -> BoxFuture<'static, Result<fr_core::tasks::Triggers>> {
        let call = self.call(fr_core::tasks::TRIGGERS, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 跟着看插件 `name` 的日志（`plugin.log`）：先来留着的最近 `limit` 条，之后有新的就来一份。
    pub fn plugin_log(&self, name: &str, limit: usize) -> crate::Samples<fr_core::plugins::Log> {
        let ask = fr_core::plugins::LogAsk {
            name: name.to_string(),
            limit,
            follow: true,
            ..Default::default()
        };
        self.samples(fr_core::plugins::method::LOG, json!(ask))
    }

    /// 插件的日志现在有哪些，不跟着看。
    pub fn plugin_log_now(
        &self,
        ask: &fr_core::plugins::LogAsk,
    ) -> BoxFuture<'static, Result<fr_core::plugins::Log>> {
        let call = self.call(fr_core::plugins::method::LOG, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 对话能导出成哪些格式（`chat.formats`）。
    pub fn chat_formats(&self) -> BoxFuture<'static, Result<Vec<fr_core::export::Format>>> {
        let call = self.call(fr_core::export::FORMATS, json!({}), Vec::new());
        async move {
            let mut listed = call.await?.0;
            parsed(listed["formats"].take())
        }
        .boxed()
    }

    /// 导出一段对话（`chat.export`）：`term` 是会话的编号，归档的带 `archive:`。
    pub fn chat_export(
        &self,
        term: &str,
        format: &str,
    ) -> BoxFuture<'static, Result<fr_core::export::Exported>> {
        let ask = json!({ "id": term, "format": format });
        let call = self.call(fr_core::export::METHOD, ask, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 卸载 kuai 技能（`skill.uninstall`）。
    pub fn skill_uninstall(&self, dir: &str) -> BoxFuture<'static, Result<()>> {
        let ask = fr_core::skill::UninstallAsk {
            dir: dir.to_string(),
        };
        let call = self.call(m::SKILL_UNINSTALL, json!(ask), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 常驻进程的情况：运行了多久、时区、开机时启动开没开。
    pub fn daemon_status(&self) -> BoxFuture<'static, Result<DaemonStatus>> {
        let call = self.call(m::DAEMON_STATUS, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 打开或关掉开机时启动，返回改完的情况。
    pub fn autostart_set(&self, enabled: bool) -> BoxFuture<'static, Result<DaemonStatus>> {
        let call = self.call(m::AUTOSTART_SET, json!({ "enabled": enabled }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 保存、清除 Windows 主机的登录密码（`daemon.logon`）。
    pub fn daemon_logon(
        &self,
        ask: fr_core::protocol::LogonAsk,
    ) -> BoxFuture<'static, Result<fr_core::protocol::LogonReply>> {
        let call = self.call(m::DAEMON_LOGON, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 等以管理员身份办的那件（`daemon.logon` 回了 `elevate`）；`cancel` 是不办了。
    pub fn daemon_logon_wait(
        &self,
        token: &str,
        cancel: bool,
    ) -> BoxFuture<'static, Result<DaemonStatus>> {
        let ask = fr_core::protocol::LogonWait {
            token: token.to_string(),
            cancel,
        };
        let call = self.call(m::DAEMON_LOGON_WAIT, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 关闭常驻进程：结束全部会话、退出，明确说启动之前一直关着。它回了话就算办成，连接随后断开。
    pub fn shutdown(&self) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::DAEMON_SHUTDOWN, json!({ "stay": true }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 重启常驻进程：用它自己这一版重新起一遍，会话留着。办成了它不回答，连接直接断。
    pub fn restart(&self) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::DAEMON_MOVE, json!({}), Vec::new());
        async move {
            match call.await {
                Ok(_) => bail!(tr("常驻进程未切换到新程序")),
                Err(err) if ApiError::code_of(&err).is_some() => Err(err),
                Err(_) => Ok(()),
            }
        }
        .boxed()
    }

    pub fn ping(&self) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::PING, json!({}), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    pub(crate) fn list_dir(
        &self,
        path: &str,
        hidden: bool,
    ) -> BoxFuture<'static, Result<DirListing>> {
        let call = self.call(
            m::DIR_LIST,
            json!({ "path": path, "hidden": hidden }),
            Vec::new(),
        );
        async move {
            let (result, _) = call.await?;
            serde_json::from_value(result).context(tr("kuaid 返回的目录格式错误"))
        }
        .boxed()
    }

    pub(crate) fn git(
        &self,
        repo: &str,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GitOutput>> {
        let call = self.call(
            m::GIT_EXEC,
            json!({ "repo": repo, "args": args }),
            stdin.unwrap_or_default(),
        );
        git_output(call)
    }

    pub(crate) fn watch(&self, repo: &str) -> ChangeStream {
        let (tx, rx) = mpsc::unbounded();
        let id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Pending::Watch(tx));
        let request = Request {
            id,
            method: m::REPO_WATCH.into(),
            params: json!({ "repo": repo }),
            bytes: 0,
        };
        if self.inner.send(request, Vec::new()).is_err() {
            // 拿掉等待项，tx 跟着丢弃，流马上结束
            self.inner.pending.lock().unwrap().remove(&id);
        }
        ChangeStream {
            rx,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id,
            }),
        }
    }

    /// `stdin` 作为请求带的字节发过去，kuaid 写进 git 的标准输入（和不流式的 `git` 请求一样）。
    pub(crate) fn git_stream(
        &self,
        repo: &str,
        args: Vec<String>,
        progress: bool,
        stdin: Option<Vec<u8>>,
    ) -> GitStream {
        let (tx, rx) = mpsc::unbounded();
        let id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Pending::Stream(tx.clone()));
        let payload = stdin.unwrap_or_default();
        let request = Request {
            id,
            method: m::GIT_EXEC.into(),
            params: json!({ "repo": repo, "args": args, "stream": true, "progress": progress }),
            bytes: payload.len() as u64,
        };
        if let Err(err) = self.inner.send(request, payload) {
            self.inner.pending.lock().unwrap().remove(&id);
            let _ = tx.unbounded_send(Err(err));
        }
        GitStream {
            rx,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id,
            }),
        }
    }

    /// 开（或者接上）一个终端：kuaid 里有名字是 `key` 的终端会话就接上它，没有就在 `cwd` 里开一个
    /// 登录 shell。返回的流先给会话的编号，再是程序的输出（接上已有会话时，开头是还原屏幕的那一段），
    /// 程序结束时给退出码。丢弃这个流只是断开，里面的程序接着跑；要结束它用 [`Self::term_close`]。
    pub fn term_open(&self, params: &TermOpen) -> TermStream {
        self.term_stream(m::TERM_OPEN, json!(params))
    }

    /// 给会话起名字（空的是改回默认的）。
    pub fn session_rename(&self, id: &str, name: &str) -> BoxFuture<'static, Result<()>> {
        self.session_set(json!({ "id": id, "name": name }))
    }

    /// 会话不自动休眠（`on`），或者恢复默认。
    pub fn session_no_sleep(&self, id: &str, on: bool) -> BoxFuture<'static, Result<()>> {
        self.session_set(json!({ "id": id, "no_sleep": on }))
    }

    /// 看过了这几个会话：主机记下，别的客户端也不再提示没看。
    pub fn session_seen(&self, ids: &[String]) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SESSION_SEEN, json!({ "ids": ids }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 马上休眠 AI 会话（能力 `sleep_now`）：AI 在工作、等确认等休眠不了时，错误里是原因。
    pub fn session_sleep(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SESSION_SLEEP, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 往终端会话的输入框里插一段字，不按回车（插件回的 [`fr_core::plugins::Insert`]）。
    pub fn session_insert(&self, term: &str, text: &str) -> BoxFuture<'static, Result<()>> {
        let params = json!({ "term": term, "text": text });
        let call = self.call(m::SESSION_INSERT, params, Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 会话不再算从预设开的（程序没起来，只是个 shell）：不叫预设的名字。
    pub fn session_drop_start(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        self.session_set(json!({ "id": id, "start": null }))
    }

    fn session_set(&self, params: serde_json::Value) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SESSION_SET, params, Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 接上指定编号的终端会话。
    pub fn term_attach(&self, term: &str, cols: u16, rows: u16) -> TermStream {
        self.term_stream(
            m::TERM_ATTACH,
            json!({ "term": term, "cols": cols, "rows": rows }),
        )
    }

    /// 只看指定编号的终端会话：不改它的大小，先收到按它现在的大小还原的屏幕，再是之后的
    /// 输出。kuaid 不指望看的这一头回答程序的话（问光标位置、颜色），这一头的仿真器也不要答；用户敲的字
    /// 照样用 [`Self::term_input`] 写。
    pub fn term_view(&self, term: &str) -> TermStream {
        self.term_stream(m::TERM_ATTACH, json!({ "term": term, "watch": true }))
    }

    /// 订阅这台电脑上的终端列表：先给现在的整份，之后有变化再给。
    pub fn term_watch(&self) -> TermListStream {
        self.list_watch(Topic::Sessions)
    }

    /// 同 [`Self::term_watch`]，只在会话的状态变了时给（不跟最后一行、「还在输出」，见
    /// [`Topic::Glance`]）：手机在后台用。主机的 kuaid 没有 `glance` 能力的照 [`Self::term_watch`]。
    pub fn glance_watch(&self) -> TermListStream {
        match self.can(protocol::CAP_GLANCE) {
            true => self.list_watch(Topic::Glance),
            false => self.list_watch(Topic::Sessions),
        }
    }

    fn list_watch(&self, topic: Topic) -> TermListStream {
        let (tx, rx) = mpsc::unbounded();
        let pending = Pending::TermList(tx.clone(), Items::default());
        let _cancel = self.subscribe(topic, pending, move |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        TermListStream { rx, _cancel }
    }

    /// 订阅这台主机上的归档：先给现在的整份，之后有变化再给。
    pub fn archive_watch(&self) -> ArchiveStream {
        let (tx, rx) = mpsc::unbounded();
        let pending = Pending::Archives(tx.clone(), Items::default());
        let _cancel = self.subscribe(Topic::Archives, pending, move |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        ArchiveStream { rx, _cancel }
    }

    /// 订阅一个主题（`events.subscribe`），推来的交给 `pending` 还原；发不出去交给 `fail`。返回的
    /// 丢弃时取消订阅。
    fn subscribe(
        &self,
        topic: Topic,
        pending: Pending,
        fail: impl FnOnce(anyhow::Error),
    ) -> Box<dyn Send> {
        let params = Subscribe {
            topics: vec![topic],
            ..Default::default()
        };
        let params = serde_json::to_value(params).unwrap_or_default();
        self.open_stream(m::EVENTS_SUBSCRIBE, params, Vec::new(), pending, fail)
    }

    /// 发一个流式的请求（`payload` 随请求带的字节）：推来的、最后的结果交给 `pending`；发不出去交给
    /// `fail`。返回的丢弃时取消。
    pub(crate) fn open_stream(
        &self,
        method: &str,
        params: Value,
        payload: Vec<u8>,
        pending: Pending,
        fail: impl FnOnce(anyhow::Error),
    ) -> Box<dyn Send> {
        let id = self.inner.next_id();
        self.inner.pending.lock().unwrap().insert(id, pending);
        if method == m::EVENTS_SUBSCRIBE {
            let subscribed = Subscribed {
                params: params.clone(),
                renewing: false,
            };
            (self.inner.subscribed.lock().unwrap()).insert(id, subscribed);
        }
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        if let Err(err) = self.inner.send(request, payload) {
            self.inner.pending.lock().unwrap().remove(&id);
            self.inner.subscribed.lock().unwrap().remove(&id);
            fail(err);
        }
        Box::new(CancelOnDrop {
            inner: Arc::downgrade(&self.inner),
            id,
        })
    }

    /// 一条归档存下的画面：和只看的 [`Self::term_view`] 一样的终端流，最后是退出码。
    pub fn archive_view(&self, id: &str) -> TermStream {
        self.term_stream(m::ARCHIVE_VIEW, json!({ "id": id }))
    }

    /// 存下终端 `term` 再结束它；`name` 是这边起的名字。
    pub fn term_archive(&self, term: &str, name: &str) -> BoxFuture<'static, Result<Archived>> {
        let call = self.call(
            m::SESSION_ARCHIVE,
            json!({ "id": term, "name": name }),
            Vec::new(),
        );
        async move { parsed(call.await?.0) }.boxed()
    }

    pub fn archive_delete(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::ARCHIVE_DELETE, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    pub fn archive_rename(&self, id: &str, name: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(
            m::ARCHIVE_RENAME,
            json!({ "id": id, "name": name }),
            Vec::new(),
        );
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 开一个对话会话（见 [`fr_core::agent`]），返回它的编号。程序在 kuaid 里启动，起不来时
    /// 会话里写着原因。
    pub fn agent_open(
        &self,
        open: &fr_core::agent::Open,
    ) -> BoxFuture<'static, Result<fr_core::agent::Opened>> {
        let call = self.call(m::CHAT_OPEN, json!(open), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 订阅对话会话 `id`（`sub`：它派出去的那个子会话，空着是它自己）：先给整份，之后给改动。
    pub fn agent_watch(&self, id: &str, sub: &str) -> AgentStream {
        let (tx, rx) = mpsc::unbounded();
        let request_id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(request_id, Pending::Agent(tx.clone()));
        let request = Request {
            id: request_id,
            method: m::CHAT_WATCH.into(),
            params: match sub {
                "" => json!({ "id": id }),
                sub => json!({ "id": id, "sub": sub }),
            },
            bytes: 0,
        };
        if let Err(err) = self.inner.send(request, Vec::new()) {
            self.inner.pending.lock().unwrap().remove(&request_id);
            let _ = tx.unbounded_send(Err(err));
        }
        AgentStream {
            rx,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id: request_id,
            }),
        }
    }

    /// 说一句话（干活时说的排队或插进这一轮）。
    pub fn agent_send(&self, send: &fr_core::agent::Send) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_SEND, json!(send), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    pub fn agent_answer(&self, answer: &fr_core::agent::Answer) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_ANSWER, json!(answer), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 换模型、思考深度、权限模式。
    pub fn agent_set(&self, set: &fr_core::agent::Set) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_SET, json!(set), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 停下这一轮。
    pub fn agent_stop(&self, stop: &fr_core::agent::Stop) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_CANCEL, json!(stop), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 排着队的话马上交给程序。
    pub fn agent_push(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_PUSH, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 旁问：问一句、打开、收起、交给子任务。
    pub fn agent_aside(&self, ask: &fr_core::agent::AsideAsk) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_ASIDE, json!(ask), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 这个会话额度重置后替不替人继续。
    pub fn agent_go_on(&self, id: &str, on: bool) -> BoxFuture<'static, Result<()>> {
        let ask = fr_core::agent::GoOn { id: id.into(), on };
        let call = self.call(m::CHAT_GO_ON, json!(ask), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 新建的对话没起来：再来一次，留着的第一句话接着交给它。
    pub fn agent_restart(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::CHAT_RESTART, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 会话里的一张图：类型和内容。
    pub fn agent_image(
        &self,
        id: &str,
        sub: &str,
        image: &str,
        talk: Option<&Value>,
    ) -> BoxFuture<'static, Result<(String, Vec<u8>)>> {
        let mut ask = json!({ "id": id, "image": image });
        if !sub.is_empty() {
            ask["sub"] = json!(sub);
        }
        if let Some(talk) = talk {
            ask["ref"] = talk.clone();
        }
        let call = self.call(m::CHAT_IMAGE, ask, Vec::new());
        async move {
            let (result, bytes) = call.await?;
            let mime = result["mime"].as_str().unwrap_or_default().to_string();
            Ok((mime, bytes))
        }
        .boxed()
    }

    /// 更早的那些条。
    pub fn agent_history(
        &self,
        ask: &fr_core::agent::HistoryAsk,
    ) -> BoxFuture<'static, Result<fr_core::agent::History>> {
        let call = self.call(m::CHAT_HISTORY, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 程序能用的模型、模式、命令（新建会话页用）。没问过的要启动程序问，几秒；问过的马上回，旧的写明
    /// `stale`。
    pub fn agent_caps(
        &self,
        ask: &fr_core::agent::CapsAsk,
    ) -> BoxFuture<'static, Result<fr_core::agent::CapsReply>> {
        let call = self.call(m::CHAT_CAPS, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 自动写提交说明用哪家程序、哪个模型。
    pub fn oneshot(&self) -> BoxFuture<'static, Result<fr_core::oneshot::Setting>> {
        let call = self.call(fr_core::oneshot::GET, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 换一家程序、换个模型，存在主机上。
    pub fn oneshot_set(
        &self,
        choice: &fr_core::oneshot::Choice,
    ) -> BoxFuture<'static, Result<fr_core::oneshot::Setting>> {
        let call = self.call(fr_core::oneshot::SET, json!(choice), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 照要提交的改动写提交说明，要等程序答完。丢弃就是取消。
    pub fn repo_message(
        &self,
        ask: &fr_core::oneshot::MessageAsk,
    ) -> BoxFuture<'static, Result<fr_core::oneshot::Message>> {
        let call = self.call(fr_core::oneshot::MESSAGE, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 各个订阅的额度。没存着的要启动程序问，第一次要几秒。
    pub fn agent_quota(
        &self,
        ask: &fr_core::quota::QuotaAsk,
    ) -> BoxFuture<'static, Result<fr_core::quota::Quota>> {
        let call = self.call(m::QUOTA_GET, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 用掉一张重置卡。
    pub fn quota_reset(
        &self,
        ask: &fr_core::quota::ResetAsk,
    ) -> BoxFuture<'static, Result<fr_core::quota::Reset>> {
        let call = self.call(m::QUOTA_RESET, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// `@` 菜单找文件。
    pub fn agent_files(
        &self,
        ask: &fr_core::agent::FilesAsk,
    ) -> BoxFuture<'static, Result<fr_core::agent::Files>> {
        let call = self.call(m::CHAT_FILES, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 开一个 SSH 会话：有同名的会话就接上，没有就由这台电脑的 kuaid 起 ssh 连。返回的流和
    /// [`Self::term_open`] 一样，多了 [`TermItem::Ssh`]。
    pub fn ssh_open(&self, params: &fr_core::protocol::SshOpen) -> TermStream {
        self.term_stream(m::SSH_OPEN, json!(params))
    }

    /// 在这台电脑上存下主机 `host` 的密码或私钥口令（`secret` 为 None 是删掉）。返回现在存着密码
    /// 的主机。
    pub fn ssh_secret(
        &self,
        host: &str,
        secret: Option<&str>,
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let call = match secret {
            Some(secret) => self.call(
                m::SSH_SECRET_SET,
                json!({ "host": host, "secret": secret }),
                Vec::new(),
            ),
            None => self.call(m::SSH_SECRET_DELETE, json!({ "host": host }), Vec::new()),
        };
        saved_hosts(call)
    }

    /// 主机 `host` 的字段 `field` 不再存着（插件连的主机的密码类）。
    pub fn ssh_secret_clear(
        &self,
        host: &str,
        field: &str,
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let params = json!({ "host": host, "field": field });
        saved_hosts(self.call(m::SSH_SECRET_DELETE, params, Vec::new()))
    }

    /// 主机 `host` 存着的密码、口令原文（插件连的主机的那一格 `field`）：点了「显示」「复制」才读。
    pub fn ssh_secret_show(&self, host: &str, field: &str) -> BoxFuture<'static, Result<String>> {
        let params = json!({ "host": host, "field": field });
        shown_secret(self.call(m::SSH_SECRET_SHOW, params, Vec::new()))
    }

    /// 同 [`Self::ssh_secret_show`]，管理的主机的。
    pub fn host_secret_show(&self, host: &str) -> BoxFuture<'static, Result<String>> {
        shown_secret(self.call(m::HOST_SECRET_SHOW, json!({ "host": host }), Vec::new()))
    }

    /// 这台电脑上哪些主机存着密码。
    pub fn ssh_secrets(&self) -> BoxFuture<'static, Result<Vec<String>>> {
        let kept = self.ssh_kept();
        async move { Ok(kept.await?.items) }.boxed()
    }

    /// 同 [`Self::ssh_secrets`]，连同插件连的主机存着哪几格、写成引用的取自哪里。
    pub fn ssh_kept(&self) -> BoxFuture<'static, Result<Kept>> {
        let call = self.call(m::SSH_SECRET_LIST, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 各类配置和名单里各台同步得怎么样；`now`：马上同步一次。
    pub fn sync_status(&self, now: bool) -> BoxFuture<'static, Result<fr_core::sync::Status>> {
        let call = self.call(m::SYNC_STATUS, json!({ "now": now }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 主机名单里的登录权、加入（`host.*`，见 [`fr_core::pass`]、[`fr_core::join`]）。
    pub fn host_act<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: impl serde::Serialize,
    ) -> BoxFuture<'static, Result<T>> {
        let call = self.call(method, json!(params), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 加入码 `id` 用了没有。
    pub fn join_state(&self, id: &str) -> BoxFuture<'static, Result<fr_core::join::State>> {
        self.host_act(m::HOST_JOIN_STATE, json!({ "id": id }))
    }

    /// 作废加入码 `id`。
    pub fn join_cancel(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::HOST_JOIN_CANCEL, json!({ "id": id }), Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 同步的一条、一台主机怎么办（`sync.retry`、`sync.join`、`sync.trust`、`sync.forget`）。
    pub fn sync_act(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> BoxFuture<'static, Result<()>> {
        let call = self.call(method, params, Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 导入：这台上存着会话的程序，各有几台。
    pub fn ssh_import_scan(&self) -> BoxFuture<'static, Result<fr_core::protocol::ImportScan>> {
        let call = self.call(m::SSH_IMPORT_SCAN, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 导入：读出一个来源里的主机（见 [`fr_core::protocol::SshImportRead`]）。
    pub fn ssh_import_read(
        &self,
        ask: &fr_core::protocol::SshImportRead,
    ) -> BoxFuture<'static, Result<fr_core::ssh_import::Batch>> {
        let call = self.call(m::SSH_IMPORT_READ, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 导入：勾选的存进这台的主机表。
    pub fn ssh_import_apply(
        &self,
        batch: &fr_core::ssh_import::Batch,
    ) -> BoxFuture<'static, Result<fr_core::protocol::SshImported>> {
        let call = self.call(m::SSH_IMPORT_APPLY, json!(batch), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 导出。
    pub fn ssh_export(
        &self,
        ask: &fr_core::protocol::SshExportAsk,
    ) -> BoxFuture<'static, Result<fr_core::protocol::SshExported>> {
        let call = self.call(m::SSH_EXPORT, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 远程页的「密钥」：`ssh.key.create` 生成、`ssh.key.import` 导入（私钥的内容是 `payload`）、
    /// `ssh.key.adopt` 导入某台 `~/.ssh` 里的一把，返回新的那把（[`fr_core::store::Key`]）；
    /// `ssh.key.delete` 删掉、`ssh.key.install` 把公钥装到主机 `ask.host` 上，返回 None。
    pub fn ssh_key(
        &self,
        method: &'static str,
        ask: fr_core::protocol::SshKeyAsk,
        payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<Option<fr_core::store::Key>>> {
        let call = self.call(method, json!(ask), payload);
        async move {
            match call.await?.0["key"].take() {
                Value::Null => Ok(None),
                key => parsed(key).map(Some),
            }
        }
        .boxed()
    }

    /// 这台电脑和它名单里各台 `~/.ssh` 里的私钥（密钥页的「未导入」）。
    pub fn ssh_key_scan(&self) -> BoxFuture<'static, Result<fr_core::protocol::KeyScan>> {
        let call = self.call(m::SSH_KEY_SCAN, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 远程页的端口转发：开、关这台电脑保存的一条，开着的由它的 kuaid 一直开着。
    /// `secrets` 同 [`Self::ssh_open`]。返回新的整份状态。
    pub fn ssh_forward_set(
        &self,
        id: &str,
        on: bool,
        secrets: std::collections::BTreeMap<String, String>,
    ) -> BoxFuture<'static, Result<Store>> {
        let ask = fr_core::protocol::ForwardAsk {
            id: id.to_string(),
            secrets,
            ..Default::default()
        };
        let method = if on {
            m::SSH_FORWARD_START
        } else {
            m::SSH_FORWARD_STOP
        };
        let call = self.call(method, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 这台电脑开着的各条端口转发连上没有。
    pub fn ssh_forwards(&self) -> BoxFuture<'static, Result<Vec<fr_core::protocol::ForwardState>>> {
        let call = self.call(m::SSH_FORWARD_STATES, json!({}), Vec::new());
        async move {
            match call.await?.0["items"].take() {
                Value::Null => Ok(Vec::new()),
                states => parsed(states),
            }
        }
        .boxed()
    }

    /// 监听在客户端的端口转发：在这台电脑上起到主机的那一段，断了它自己重连。丢弃返回的流就是停下。
    pub fn ssh_forward_open(
        &self,
        id: &str,
        secrets: std::collections::BTreeMap<String, String>,
    ) -> crate::Samples<fr_core::protocol::ForwardNow> {
        let ask = fr_core::protocol::ForwardAsk {
            id: id.to_string(),
            secrets,
            ..Default::default()
        };
        self.samples(m::SSH_FORWARD_OPEN, json!(ask))
    }

    /// 同 [`Self::ssh_forward_open`]，不用先存一条：到远程页的主机 `host` 自己的端口 `port`。对面要有
    /// [`fr_core::protocol::CAP_DESKTOP`]。
    pub fn ssh_forward_to(
        &self,
        host: &str,
        port: u16,
    ) -> crate::Samples<fr_core::protocol::ForwardNow> {
        let ask = fr_core::protocol::ForwardAsk {
            host: host.to_string(),
            port,
            ..Default::default()
        };
        self.samples(m::SSH_FORWARD_OPEN, json!(ask))
    }

    /// 把这台电脑的 kuaid 名单里一台主机（或它名下的 `sa>sb`）上的端口转到这台电脑上（见
    /// [`HostForward`]）：它另起只做转发的 ssh，登录要密码、口令、确认主机密钥时照旧在这边问（`name`
    /// 是那台的名字，`jumps` 是依次经过的跳板机的 id 和名字：问的是哪一台写得明白）。开起来了来它
    /// 监听的端口，之后一直开着；ssh 断了、名单里这台主机的设置改了，以一个错误结束。丢弃返回的流
    /// 就是停下。
    pub fn host_forward(
        &self,
        ask: &HostForward,
        name: Option<&str>,
        jumps: &[(String, String)],
    ) -> crate::ForwardStream {
        let names = Names {
            target: ask.host.clone(),
            name: name.map(str::to_string),
            jumps: jumps.to_vec(),
        };
        self.forward_stream(json!(ask), names)
    }

    fn forward_stream(&self, params: Value, names: Names) -> crate::ForwardStream {
        let (tx, rx) = mpsc::unbounded();
        let id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Pending::Forward(tx.clone(), names));
        let request = Request {
            id,
            method: m::HOST_FORWARD.into(),
            params,
            bytes: 0,
        };
        if let Err(err) = self.inner.send(request, Vec::new()) {
            self.inner.pending.lock().unwrap().remove(&id);
            let _ = tx.unbounded_send(Err(err));
        }
        crate::ForwardStream {
            rx,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id,
            }),
        }
    }

    /// 这台电脑保存的主机 `host` 的负载：隔几秒来一份，`top` 时连同占用最多的进程。`secrets` 同
    /// [`Self::ssh_open`]；不问人，连不上就结束。
    pub fn ssh_load(
        &self,
        host: &str,
        secrets: std::collections::BTreeMap<String, String>,
        top: bool,
    ) -> crate::Samples<SystemInfo> {
        let ask = fr_core::protocol::SshLoadAsk {
            host: host.to_string(),
            secrets,
            top,
        };
        self.samples(m::SSH_LOAD, json!(ask))
    }

    /// 这台主机的信息：约 2 秒一份。没有 [`fr_core::protocol::CAP_SYSTEM`] 的主机不要问。
    pub fn system_watch(&self) -> crate::Samples<SystemInfo> {
        self.samples(m::SYSTEM_WATCH, json!(SystemAsk::default()))
    }

    /// 各个进程、在听着的端口，约 2 秒一份；`all` 连同不是会话里的进程。没有 [`fr_core::protocol::CAP_USES`] 的主机
    /// 不要问，下面两个也是。
    pub fn system_uses(&self, all: bool) -> crate::Samples<fr_core::system::Uses> {
        self.samples(m::SYSTEM_USES, json!(fr_core::system::UsesAsk { all }))
    }

    /// 占用的走势。
    pub fn system_trend(
        &self,
        span: fr_core::system::Span,
    ) -> BoxFuture<'static, Result<fr_core::system::Trend>> {
        let ask = json!(fr_core::system::TrendAsk { span });
        let call = self.call(m::SYSTEM_TREND, ask, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 结束一个进程，等它退出。
    pub fn system_end(&self, ask: fr_core::system::EndAsk) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SYSTEM_END, json!(ask), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 同上，只有系统、CPU、内存、磁盘。
    pub fn system_brief(&self) -> crate::Samples<SystemInfo> {
        let ask = SystemAsk {
            brief: true,
            hosts: None,
        };
        self.samples(m::SYSTEM_WATCH, json!(ask))
    }

    /// 这台主机和它名单里的各台：CPU、内存、磁盘，哪台变了来一份新的。`hosts` 是没连着的连不连。
    pub fn system_hosts(&self, hosts: AskHosts) -> crate::Samples<HostsInfo> {
        let ask = SystemAsk {
            brief: true,
            hosts: Some(hosts),
        };
        self.samples(m::SYSTEM_WATCH, json!(ask))
    }

    pub(crate) fn samples<T>(&self, method: &str, params: Value) -> crate::Samples<T> {
        let (tx, rx) = mpsc::unbounded();
        let cancel = self.stream_of(method, params, Pending::Load(tx.clone()), |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        crate::Samples {
            rx,
            _cancel: Box::new(cancel),
            what: std::marker::PhantomData,
        }
    }

    pub(crate) fn work(&self, method: &str, params: Value) -> Work {
        let (tx, rx) = mpsc::unbounded();
        let cancel = self.stream_of(method, params, Pending::Work(tx.clone()), |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        Work {
            rx,
            owner: self.inner.owner(cancel.id),
            _cancel: Box::new(cancel),
        }
    }

    /// 发一个一块块回的请求；发不出去的经 `failed` 交出原因。回的丢弃就是取消。
    fn stream_of(
        &self,
        method: &str,
        params: Value,
        pending: Pending,
        failed: impl FnOnce(anyhow::Error),
    ) -> CancelOnDrop {
        let id = self.inner.next_id();
        self.inner.pending.lock().unwrap().insert(id, pending);
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: 0,
        };
        if let Err(err) = self.inner.send(request, Vec::new()) {
            self.inner.pending.lock().unwrap().remove(&id);
            failed(err);
        }
        CancelOnDrop {
            inner: Arc::downgrade(&self.inner),
            id,
        }
    }

    /// 开、关 SSH 终端 `term` 的「记录输出」：输出去掉控制序列，记到那台电脑的一个文件里
    /// （路径在返回的 [`fr_core::protocol::SshBrief::record`] 里）。
    pub fn ssh_record(
        &self,
        term: &str,
        on: bool,
    ) -> BoxFuture<'static, Result<fr_core::protocol::SshBrief>> {
        let call = self.call(
            m::TERM_RECORD,
            json!({ "term": term, "on": on }),
            Vec::new(),
        );
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 远程页的「文件」：列出一个目录。`ask.place.host` 是这台电脑保存的主机的 id，由它的
    /// kuaid 经 SFTP 去读写；为空是这台电脑自己的文件。`ask.secrets` 同 [`Self::ssh_open`]。
    pub fn sftp_list(
        &self,
        ask: fr_core::protocol::SftpAsk,
    ) -> BoxFuture<'static, Result<fr_core::protocol::SftpListing>> {
        let call = self.call(m::SFTP_LIST, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 一个文件或目录；不存在是 None。
    pub fn sftp_stat(
        &self,
        ask: fr_core::protocol::SftpAsk,
    ) -> BoxFuture<'static, Result<Option<fr_core::protocol::SftpEntry>>> {
        let call = self.call(m::SFTP_STAT, json!(ask), Vec::new());
        async move { parsed(call.await?.0["entry"].take()) }.boxed()
    }

    /// `sftp.mkdir`、`sftp.remove`（目录连同里面的全部内容）、`sftp.rename`（到 `ask.to`，同一台上的完整
    /// 路径；目标已有时报错）、`sftp.chmod`（`ask.mode`）。
    pub fn sftp_do(
        &self,
        method: &'static str,
        ask: fr_core::protocol::SftpAsk,
    ) -> BoxFuture<'static, Result<()>> {
        let call = self.call(method, json!(ask), Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 打开一个文件，之后一块块读（[`Self::sftp_read`]）或者写（`ask.write`，[`Self::sftp_write`]），
    /// 最后 [`Self::sftp_close`]。返回句柄；读的还有文件的大小、修改时间、权限。两头不在同一台电脑的
    /// kuaid 这边的传输用（同一边的用 [`Self::sftp_copy`]）。
    pub fn sftp_open(
        &self,
        ask: fr_core::protocol::SftpAsk,
    ) -> BoxFuture<'static, Result<(u64, Option<fr_core::protocol::SftpEntry>)>> {
        let call = self.call(m::SFTP_OPEN, json!(ask), Vec::new());
        async move {
            let mut result = call.await?.0;
            let handle = result["handle"]
                .as_u64()
                .context(tr("常驻进程返回的结果格式错误"))?;
            Ok((handle, parsed(result["entry"].take())?))
        }
        .boxed()
    }

    /// 接着读一块；空的是读完了。
    pub fn sftp_read(&self, handle: u64) -> BoxFuture<'static, Result<Vec<u8>>> {
        let call = self.call(m::SFTP_READ, json!({ "handle": handle }), Vec::new());
        async move { Ok(call.await?.1) }.boxed()
    }

    /// 接着写一块。
    pub fn sftp_write(&self, handle: u64, data: Vec<u8>) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SFTP_WRITE, json!({ "handle": handle }), data);
        async move { call.await.map(drop) }.boxed()
    }

    /// 关上。写的那一头：`from` 是来源的修改时间和权限，照着设；None 是没传完，写了一半的删掉。
    pub fn sftp_close(
        &self,
        handle: u64,
        from: Option<fr_core::protocol::SftpEntry>,
    ) -> BoxFuture<'static, Result<()>> {
        let params = fr_core::protocol::SftpHandle { handle, from };
        let call = self.call(m::SFTP_CLOSE, json!(params), Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 在两处之间传一个文件或整个目录，由这台电脑的 kuaid 直接传。丢弃返回的流就是取消。
    pub fn sftp_copy(&self, ask: fr_core::protocol::SftpCopy) -> crate::CopyStream {
        let (tx, rx) = mpsc::unbounded();
        let id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Pending::Copy(tx.clone()));
        let request = Request {
            id,
            method: m::SFTP_COPY.into(),
            params: json!(ask),
            bytes: 0,
        };
        if let Err(err) = self.inner.send(request, Vec::new()) {
            self.inner.pending.lock().unwrap().remove(&id);
            let _ = tx.unbounded_send(Err(err));
        }
        crate::CopyStream {
            rx,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id,
            }),
        }
    }

    fn term_stream(&self, method: &str, params: Value) -> TermStream {
        let (tx, rx) = mpsc::unbounded();
        let backlog = Arc::new(Backlog::default());
        let id = self.inner.next_id();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Pending::Term(tx.clone(), backlog.clone()));
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: 0,
        };
        if let Err(err) = self.inner.send(request, Vec::new()) {
            self.inner.pending.lock().unwrap().remove(&id);
            let _ = tx.unbounded_send(Err(err));
        }
        TermStream {
            rx,
            backlog,
            ended: false,
            _cancel: Box::new(CancelOnDrop {
                inner: Arc::downgrade(&self.inner),
                id,
            }),
        }
    }

    /// 往终端里送一段字（`term.send`）：程序开了括号粘贴时由 kuaid 包上，多行的字不会被当成几次回车。
    pub fn term_send(&self, send: &protocol::TermSend) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::TERM_SEND, json!(send), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 为会话新建的工作树现在怎样（`worktree.status`，能力 `worktree`）。
    pub fn worktree_status(
        &self,
        made: &fr_core::worktree::Made,
    ) -> BoxFuture<'static, Result<fr_core::worktree::Status>> {
        let call = self.call(m::WORKTREE_STATUS, json!(made), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 删除工作树 `path`，分支留着（`worktree.remove`）。有会话开在里面、有未提交的改动时报错。
    pub fn worktree_remove(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(
            m::WORKTREE_REMOVE,
            json!({ "repo": repo, "path": path }),
            Vec::new(),
        );
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 主机上 AI 程序的版本、登录状态（`programs.status`，能力 `programs`）。
    pub fn programs_status(
        &self,
        ask: &fr_core::programs::ProgramsAsk,
    ) -> BoxFuture<'static, Result<fr_core::programs::Programs>> {
        let call = self.call(m::PROGRAMS_STATUS, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 一家程序在主机上的配置目录和登录的账号（`preset.homes`，能力 `preset_program`）。
    pub fn preset_homes(
        &self,
        ask: &fr_core::programs::HomesAsk,
    ) -> BoxFuture<'static, Result<fr_core::programs::Homes>> {
        let call = self.call(m::PRESET_HOMES, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 预设的命令是包装脚本、别名时它运行的程序和设的配置目录（`preset.inspect`，能力 `preset_program`）。
    pub fn preset_inspect(
        &self,
        command: &str,
    ) -> BoxFuture<'static, Result<fr_core::programs::Inspected>> {
        let ask = fr_core::programs::InspectAsk {
            command: command.to_string(),
        };
        let call = self.call(m::PRESET_INSPECT, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 网页访问的设置、已登录的浏览器（`web.get`，能力 `web`）。
    pub fn web_get(&self) -> BoxFuture<'static, Result<fr_core::web::Status>> {
        let call = self.call(m::WEB_GET, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 改网页访问的设置（`web.set`）：没给的不变；返回新的状态。
    pub fn web_set(
        &self,
        set: &fr_core::web::Set,
    ) -> BoxFuture<'static, Result<fr_core::web::Status>> {
        let call = self.call(m::WEB_SET, json!(set), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 生成一次有效的登录码（`web.code`）。
    pub fn web_code(&self) -> BoxFuture<'static, Result<fr_core::web::Code>> {
        let call = self.call(m::WEB_CODE, json!({}), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 让一个浏览器重新登录（`web.revoke`）。
    pub fn web_revoke(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::WEB_REVOKE, json!({ "id": id }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 仓库 `repo` 的工作树（`worktree.list`）。
    pub fn worktree_list(
        &self,
        repo: &str,
    ) -> BoxFuture<'static, Result<Vec<fr_core::worktree::Row>>> {
        let call = self.call(m::WORKTREE_LIST, json!({ "repo": repo }), Vec::new());
        async move {
            match call.await?.0["items"].take() {
                Value::Null => Ok(Vec::new()),
                rows => parsed(rows),
            }
        }
        .boxed()
    }

    /// 恢复休眠的终端 `term`，不带输入（`term.wake`，能力 `term_wake`）。恢复的进展看终端列表里的
    /// [`fr_core::protocol::TermSlept`]。
    pub fn term_wake(&self, term: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::TERM_WAKE, json!({ "id": term }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 把用户敲的字写给终端里的程序。
    pub fn term_input(&self, term: &str, bytes: Vec<u8>) {
        let request = Request {
            id: 0,
            method: m::TERM_INPUT.into(),
            params: json!({ "term": term }),
            bytes: bytes.len() as u64,
        };
        let _ = self.inner.send(request, bytes);
    }

    pub fn term_resize(&self, term: &str, cols: u16, rows: u16) {
        self.resize_term(json!({ "term": term, "cols": cols, "rows": rows }));
    }

    /// 同 [`Self::term_resize`]，只在这一头看着时有效（手机）：不看了（断开、切走）kuaid 改回原来的
    /// 大小。旧的 kuaid 不认，当成一般的改大小。
    pub fn term_hold(&self, term: &str, cols: u16, rows: u16) {
        self.resize_term(json!({ "term": term, "cols": cols, "rows": rows, "hold": true }));
    }

    fn resize_term(&self, params: Value) {
        let request = Request {
            id: 0,
            method: m::TERM_RESIZE.into(),
            params,
            bytes: 0,
        };
        let _ = self.inner.send(request, Vec::new());
    }

    /// 结束终端里的程序，kuaid 不再留着这个会话。
    pub fn term_close(&self, term: &str) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::SESSION_CLOSE, json!({ "id": term }), Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 终端里除了 shell 还有哪些程序在跑（名字，查不到名字的是空串）。shell 闲着时是空的。
    pub fn term_programs(&self, term: &str) -> BoxFuture<'static, Result<Vec<String>>> {
        let call = self.call(m::TERM_PROGRAMS, json!({ "term": term }), Vec::new());
        async move {
            let (mut result, _) = call.await?;
            serde_json::from_value(result["items"].take()).context(tr("常驻进程返回的结果格式错误"))
        }
        .boxed()
    }

    /// kuaid 里现在有哪些终端会话（含 SSH 会话）。
    pub fn term_list(&self) -> BoxFuture<'static, Result<Vec<TermInfo>>> {
        let call = self.call(m::SESSION_LIST, json!({}), Vec::new());
        async move {
            let (mut result, _) = call.await?;
            parsed(result["items"].take())
        }
        .boxed()
    }

    /// 把一个文件传到服务器上：kuaid 放在 `~/.kuai/drop/` 下（重名的换个名字，过几天自己清掉），
    /// 传完给出它在服务器上的完整路径。往终端里发图片、文件用：终端只能过文字，文件走这里，
    /// 再把路径贴进终端。`name` 是文件名，kuaid 会把贴进 shell 要加引号的字符换掉。
    pub fn upload(&self, name: &str, source: UploadSource) -> UploadStream {
        let inner = Arc::downgrade(&self.inner);
        let first = FilePut {
            name: name.to_string(),
            ..Default::default()
        };
        UploadStream::spawn(move |tx| upload_blocking(&inner, first, source, tx))
    }

    /// `confine`：只认仓库里的（见 `fr_core::files::confined`）。
    pub(crate) fn fs_list(
        &self,
        repo: &str,
        dir: &str,
        confine: bool,
    ) -> BoxFuture<'static, Result<Vec<FsEntry>>> {
        let mut params = json!({ "repo": repo, "path": dir });
        if confine {
            params["confine"] = json!(true);
        }
        let call = self.call(m::FS_LIST, params, Vec::new());
        async move {
            let (mut result, _) = call.await?;
            serde_json::from_value(result["items"].take()).context(tr("常驻进程返回的结果格式错误"))
        }
        .boxed()
    }

    pub(crate) fn fs_repos(&self, repo: &str) -> BoxFuture<'static, Result<SubRepos>> {
        let call = self.call(m::REPO_SUBREPOS, json!({ "repo": repo }), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_stat(
        &self,
        repo: &str,
        path: &str,
        confine: bool,
    ) -> BoxFuture<'static, Result<FsStat>> {
        let mut params = json!({ "repo": repo, "path": path });
        if confine {
            params["confine"] = json!(true);
        }
        let call = self.call(m::FS_STAT, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_read(
        &self,
        repo: &str,
        path: &str,
        (offset, len): (u64, u64),
        whole: Option<u64>,
        confine: bool,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        let mut params = json!({ "repo": repo, "path": path, "offset": offset, "len": len });
        if let Some(whole) = whole {
            params["whole"] = json!(whole);
        }
        if confine {
            params["confine"] = json!(true);
        }
        let call = self.call(m::FS_READ, params, Vec::new());
        async move {
            let (result, bytes) = call.await?;
            Ok((parsed(result)?, bytes))
        }
        .boxed()
    }

    pub(crate) fn fs_preview(
        &self,
        repo: &str,
        path: &str,
        confine: bool,
        accept: &[fr_core::preview::Accept],
    ) -> BoxFuture<'static, Result<fr_core::preview::Preview>> {
        let mut params = json!({ "repo": repo, "path": path });
        if confine {
            params["confine"] = json!(true);
        }
        if !accept.is_empty() {
            params["accept"] = json!(accept);
        }
        let call = self.call(fr_core::preview::METHOD, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_rotate(
        &self,
        params: &fr_core::protocol::FsRotate,
    ) -> BoxFuture<'static, Result<FsWritten>> {
        let call = self.call(m::FS_ROTATE, json!(params), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_preview_diff(
        &self,
        ask: &fr_core::preview_diff::Ask,
    ) -> BoxFuture<'static, Result<fr_core::preview_diff::Compared>> {
        let call = self.call(fr_core::preview_diff::METHOD, json!(ask), Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_write(
        &self,
        params: FsWrite,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<FsWritten>> {
        let call = self.call(m::FS_WRITE, json!(params), bytes);
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 结果是一个 JSON 对象、别的没有的那几个（映射到本机用的 `fs.pwrite`、`fs.space` 这些）。
    pub(crate) fn fs_call<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &str,
        params: Value,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<T>> {
        let call = self.call(method, params, bytes);
        async move { parsed(call.await?.0) }.boxed()
    }

    pub(crate) fn fs_list_all(
        &self,
        repo: &str,
        dir: &str,
    ) -> BoxFuture<'static, Result<Vec<FsEntry>>> {
        let params = json!({ "repo": repo, "path": dir, "all": true });
        let call = self.call(m::FS_LIST, params, Vec::new());
        async move {
            let (mut result, _) = call.await?;
            serde_json::from_value(result["items"].take()).context(tr("常驻进程返回的结果格式错误"))
        }
        .boxed()
    }

    /// 只看成没成的那几个（建目录、删除、改名）。
    pub(crate) fn fs_simple(&self, method: &str, params: Value) -> BoxFuture<'static, Result<()>> {
        let call = self.call(method, params, Vec::new());
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 把仓库里的一个文件一段段读回来，存到本机的 `dest`。
    ///
    /// 每一段 kuaid 都重新打开文件读：读的中途文件被改了（大小、修改时间和第一段时不一样）、变短了
    /// 就失败，临时文件删掉，原来的 `dest` 不动。原来照样存下，是新旧拼起来的、或者截断的内容。
    pub(crate) fn fs_download(&self, repo: &str, path: &str, dest: PathBuf) -> UploadStream {
        let inner = Arc::downgrade(&self.inner);
        let (repo, path) = (repo.to_string(), path.to_string());
        UploadStream::spawn(move |tx| {
            let mut part = crate::local::PartFile::create(&dest)?;
            let mut sent = 0;
            let mut first: Option<FsStat> = None;
            loop {
                let connection = inner.upgrade().context(tr("连接已关闭"))?;
                let params = json!({ "repo": repo, "path": path, "offset": sent });
                let call = connection.call(m::FS_READ, params, Vec::new());
                drop(connection);
                let (result, bytes) = futures::executor::block_on(call)?;
                let stat: FsStat = parsed(result)?;
                let total = first.get_or_insert(stat).size;
                let changed =
                    first.is_some_and(|was| was.size != stat.size || was.mtime != stat.mtime);
                if changed || (bytes.is_empty() && sent < total) {
                    bail!(tr("下载期间文件已更改，请重试。"));
                }
                part.write(&bytes)?;
                sent += bytes.len() as u64;
                let progress = UploadItem::Progress {
                    sent,
                    total: total.max(sent),
                };
                // 没人等了（用户取消了）：不传了，临时文件跟着 part 删掉
                if tx.unbounded_send(Ok(progress)).is_err() {
                    return Ok(());
                }
                if sent >= total {
                    break;
                }
            }
            part.finish()?;
            let _ = tx.unbounded_send(Ok(UploadItem::Done(dest.to_string_lossy().into_owned())));
            Ok(())
        })
    }

    /// 把本机的 `source` 传到仓库里的 `path`。`expect`：见 [`FilePut::expect`]。
    pub(crate) fn fs_upload(
        &self,
        repo: &str,
        path: &str,
        source: PathBuf,
        overwrite: bool,
        expect: Option<fr_core::protocol::FsExpect>,
    ) -> UploadStream {
        let inner = Arc::downgrade(&self.inner);
        let first = FilePut {
            repo: repo.to_string(),
            path: path.to_string(),
            overwrite,
            expect,
            ..Default::default()
        };
        UploadStream::spawn(move |tx| {
            upload_blocking(&inner, first, UploadSource::File(source), tx)
        })
    }

    /// 发一个请求，等它的响应。返回的 future 被丢弃时向 kuaid 发取消。
    pub(crate) fn call(
        &self,
        method: &str,
        params: Value,
        payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<(Value, Vec<u8>)>> {
        self.inner.call(method, params, payload)
    }
}

/// kuaid 回的 git 结果：结果里是退出码和标准错误，附带的字节是标准输出。
fn git_output(
    call: BoxFuture<'static, Result<(Value, Vec<u8>)>>,
) -> BoxFuture<'static, Result<GitOutput>> {
    async move {
        let (result, stdout) = call.await?;
        let result: GitResult =
            serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
        Ok(GitOutput {
            code: result.code,
            stdout,
            stderr: result.stderr,
            elapsed: Duration::from_millis(result.ms),
        })
    }
    .boxed()
}

/// `*.secret.show` 的回答里的原文。
fn shown_secret(
    call: BoxFuture<'static, Result<(Value, Vec<u8>)>>,
) -> BoxFuture<'static, Result<String>> {
    async move {
        let (mut result, _) = call.await?;
        parsed(result["secret"].take())
    }
    .boxed()
}

/// `ssh.secret.*` 的结果：`{items: [id]}`。
/// 「远程」页的主机存着哪些密码类（[`Connection::ssh_kept`]），原文要看时再读。
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Kept {
    /// 用 SSH 连、存着密码或口令的主机
    pub items: Vec<String>,
    /// 插件连的主机 → 存着的那几格
    pub fields: HashMap<String, Vec<String>>,
    /// 主机 → 写成引用的：字段（SSH 的是空的）→ 引用
    pub refs: HashMap<String, std::collections::BTreeMap<String, fr_core::secrets::SecretRef>>,
}

fn saved_hosts(
    call: BoxFuture<'static, Result<(Value, Vec<u8>)>>,
) -> BoxFuture<'static, Result<Vec<String>>> {
    async move {
        let (mut result, _) = call.await?;
        parsed(result["items"].take())
    }
    .boxed()
}

pub(crate) fn parsed<T: serde::de::DeserializeOwned>(result: Value) -> Result<T> {
    serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))
}

/// 订阅推来的一条。
fn event(response: &mut Response) -> Result<Event> {
    parsed(response.result.take().unwrap_or_default())
}

/// 会话列表：没再推的那几个，相对的时间加上收到以后过了多久。
fn sessions(items: &Items) -> Result<Vec<TermInfo>> {
    let list = items.list_aged::<TermInfo>("session")?;
    Ok((list.into_iter())
        .map(|(mut info, age)| {
            let ms = age.as_millis() as u64;
            info.age += age.as_secs();
            info.idle_ms = info.idle_ms.map(|idle| idle + ms);
            info.work_ms = info.work_ms.map(|work| work + ms);
            info.seen_ms = info.seen_ms.map(|seen| seen + ms);
            info
        })
        .collect())
}

/// 定时任务的整份。主机的钟按收到的时刻往后数（见 [`fr_core::tasks::Clock::seen`]）。
fn task_file(items: &Items, root: bool) -> Result<TaskFile> {
    let clock = items.list_aged::<fr_core::tasks::Clock>("clock")?;
    let clock = clock.into_iter().next().map(|(mut clock, age)| {
        clock.seen = Moment::now() - age;
        clock
    });
    Ok(TaskFile {
        tasks: items.list("task")?,
        runs: items.list("run")?,
        clock,
        root,
        ..TaskFile::default()
    })
}

/// 上传的那个线程：一块块读、一块块发，每块等 kuaid 回一声。`first` 是第一块带的参数：
/// 文件名，或者传到哪个仓库的哪个路径。
fn upload_blocking(
    inner: &Weak<Inner>,
    first: FilePut,
    source: UploadSource,
    tx: &mpsc::UnboundedSender<Result<UploadItem>>,
) -> Result<()> {
    let (mut reader, total): (Box<dyn Read>, u64) = match source {
        UploadSource::File(path) => {
            let file =
                File::open(&path).with_context(|| tf!("无法打开 {path}", path = path.display()))?;
            let total = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            (Box::new(file), total)
        }
        UploadSource::Open(file) => {
            // 管道这类问不出大小的是 0：进度里的总数跟着已经传的走
            let total = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            (Box::new(file), total)
        }
        UploadSource::Bytes(bytes) => {
            let total = bytes.len() as u64;
            (Box::new(Cursor::new(bytes)), total)
        }
    };
    let mut read_chunk = move || -> Result<Vec<u8>> {
        let mut chunk = Vec::with_capacity(UPLOAD_CHUNK);
        reader
            .by_ref()
            .take(UPLOAD_CHUNK as u64)
            .read_to_end(&mut chunk)
            .context(tr("读取文件失败"))?;
        Ok(chunk)
    };
    let mut upload = String::new();
    // 多读一块：下一块是空的，这一块就是最后一块
    let mut current = read_chunk()?;
    loop {
        let next = read_chunk()?;
        let done = next.is_empty();
        let params = match upload.is_empty() {
            true => FilePut {
                done,
                ..first.clone()
            },
            false => FilePut {
                upload: upload.clone(),
                done,
                ..Default::default()
            },
        };
        let connection = inner.upgrade().context(tr("连接已关闭"))?;
        let call = connection.call(m::FS_UPLOAD, json!(params), current);
        drop(connection);
        let (result, _) = futures::executor::block_on(call)?;
        let reply: FilePutReply =
            serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
        upload = reply.upload;
        let progress = UploadItem::Progress {
            sent: reply.received,
            total: total.max(reply.received),
        };
        if tx.unbounded_send(Ok(progress)).is_err() {
            // 没人等了（用户取消了）：不传了，让 kuaid 把收到的删掉
            if !done && let Some(connection) = inner.upgrade() {
                let abort = FilePut {
                    upload,
                    abort: true,
                    ..Default::default()
                };
                let request = Request {
                    id: 0,
                    method: m::FS_UPLOAD.into(),
                    params: json!(abort),
                    bytes: 0,
                };
                let _ = connection.send(request, Vec::new());
            }
            return Ok(());
        }
        if done {
            let path = reply.path.context(tr("常驻进程返回的结果格式错误"))?;
            let _ = tx.unbounded_send(Ok(UploadItem::Done(path)));
            return Ok(());
        }
        current = next;
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // 关掉标准输入，转接程序读到结尾就退出；再结束它，免得它卡住不退（只结束它自己：它下面
        // 挂着它拉起的常驻进程和终端）
        self.inner.outgoing.lock().unwrap().take();
        // 等它退出放到后台线程里做，不卡住丢弃最后一个连接的那个线程（多半是界面线程）。线程起不来
        // 才在这里做
        let inner = self.inner.clone();
        let reap = move || {
            inner.link.kill();
            let _ = inner.link.wait();
        };
        let spawned = std::thread::Builder::new()
            .name("fr-ssh-reaper".into())
            .spawn(reap.clone());
        if spawned.is_err() {
            reap();
        }
    }
}

/// 把这台电脑用的 kuaid 装到 `~/.kuai` 下（已经是这一版就不动），新装的话清掉没人用的旧版本。
/// 返回装好的程序、这次装没装。同时来的几条连接（启动时本机和各台主机一起连）排着队装，不抢着写
/// 同一个文件。
fn install_local(binaries: &Binaries) -> Result<(PathBuf, bool)> {
    static INSTALLING: Mutex<()> = Mutex::new(());
    let _one = INSTALLING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (exe, installed) = binaries.install_local(&local_home())?;
    if installed {
        let mut clean = Command::new(&exe);
        clean
            .arg("--installed")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut clean);
        let _ = launch(&mut clean).and_then(|mut clean| clean.wait());
    }
    Ok((exe, installed))
}

/// 本机的 kuaid 把 `.kuai` 放在谁的主目录下：和 kuaid 自己认的一样（`FR_KUAID_HOME` 测试时用，
/// 各平台都认，见 kuaid 的 `dirs::home_dir`）。原来 Linux 上不认，测试实例往平时的 `~/.kuai` 里装 kuaid。
fn local_home() -> PathBuf {
    match std::env::var_os("FR_KUAID_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()),
    }
}

/// 这台电脑上的 kuaid 的目录（`~/.kuai`）：各个版本的程序在它下面，`run` 里是常驻进程用的文件。
pub fn local_kuai_root() -> PathBuf {
    local_home().join(".kuai")
}

/// 客户端放套接字、锁文件的目录（Unix 上的单实例、askpass）：`$XDG_RUNTIME_DIR/kuai`（只给自己，
/// 退出登录就清掉），没有 `XDG_RUNTIME_DIR` 时是 `~/.kuai/run`。不放程序所在的目录：装在 /opt
/// 这类目录时写不进去，路径长了还会超过 Unix 套接字地址的上限（108 字节）。
///
/// 只用只给自己的目录：是目录（不是链接）、属主是自己，权限松了收紧成 0700；`XDG_RUNTIME_DIR` 下的
/// 不是这样（变量设错了、目录是别人的）就用 `~/.kuai/run`。都不行时照样返回后者，绑定套接字时报错。
#[cfg(unix)]
pub fn local_run_dir() -> PathBuf {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
    let private = |dir: &Path| -> bool {
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
        let Ok(meta) = std::fs::symlink_metadata(dir) else {
            return false;
        };
        if !meta.is_dir() {
            return false;
        }
        // 自己是谁：/proc/self 的属主（Linux）；看不到就不比
        if let Ok(me) = std::fs::metadata("/proc/self")
            && me.uid() != meta.uid()
        {
            return false;
        }
        meta.mode() & 0o077 == 0
            || std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_ok()
    };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .map(|dir| dir.join("kuai"));
    if let Some(dir) = runtime
        && private(&dir)
    {
        return dir;
    }
    let fallback = local_kuai_root().join("run");
    let _ = private(&fallback);
    fallback
}

impl Inner {
    /// 记下这台主机上插件带来的程序、哪些程序能开成对话（[`fr_core::program::hosted`]）。
    fn note_programs(&self, hosted: &fr_core::program::Hosted) {
        let machine = self.machine.lock().unwrap();
        match self.here.load(Ordering::Acquire) {
            true => fr_core::program::hosted_here(&machine, hosted),
            false => fr_core::program::hosted(&machine, hosted),
        }
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// 发一个请求，等它的响应。返回的 future 被丢弃时向 kuaid 发取消。
    fn call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<(Value, Vec<u8>)>> {
        self.call_with_id(method, params, payload).1
    }

    /// 同 [`Self::call`]，另外给出请求的编号（取消要用）。
    fn call_with_id(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        payload: Vec<u8>,
    ) -> (u64, Reply) {
        let id = self.next_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, Pending::Call(tx));
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        if let Err(err) = self.send(request, payload) {
            self.pending.lock().unwrap().remove(&id);
            return (id, future::ready(Err(err)).boxed());
        }
        let guard = CancelOnDrop {
            inner: Arc::downgrade(self),
            id,
        };
        let call = async move {
            let result = rx.await;
            drop(guard);
            result.unwrap_or_else(|_| Err(anyhow!(tr("主机连接已断开"))))
        };
        (id, call.boxed())
    }

    /// 请本机的 kuaid 连主机 `target`、测试连接，等它的结果。途中的进度报给 `options.on_stage`、
    /// 装了 kuaid 记在 `installing` 上；它替 ssh 问的话在这边问人（见 [`Self::ask`]），`target` 的
    /// 回答记在 `typed` 上。登录阶段失败的错误是 [`LoginFailure`]。返回的 future 被丢弃时取消。
    fn dial(
        self: &Arc<Self>,
        (method, params): (&str, Value),
        target: &str,
        options: &HostOptions,
        (installing, typed): (Arc<AtomicBool>, TypedSecret),
    ) -> BoxFuture<'static, Result<Value>> {
        let id = self.next_id();
        let (done, result) = oneshot::channel();
        let dial = Dial {
            done,
            on_stage: options.on_stage.clone(),
            installing,
            names: Names {
                target: target.to_string(),
                name: options.name.clone(),
                jumps: options.jumps.clone(),
            },
            typed,
        };
        self.pending.lock().unwrap().insert(id, Pending::Dial(dial));
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: 0,
        };
        if let Err(err) = self.send(request, Vec::new()) {
            self.pending.lock().unwrap().remove(&id);
            return future::ready(Err(err)).boxed();
        }
        let guard = CancelOnDrop {
            inner: Arc::downgrade(self),
            id,
        };
        async move {
            let result = result.await;
            drop(guard);
            result
                .unwrap_or_else(|_| Err(anyhow!(tr("主机连接已断开"))))
                // 本机 kuaid 回的错误都带错误码；不带的是和它的连接断了
                .map_err(|err| match ApiError::code_of(&err) {
                    Some(_) => LoginFailure::of(err),
                    None => LocalTrouble::lost(err),
                })
        }
        .boxed()
    }

    fn send(&self, request: Request, payload: Vec<u8>) -> Result<()> {
        let outgoing = self.outgoing.lock().unwrap();
        let sender = outgoing.as_ref().context(tr("连接已关闭"))?;
        sender
            .send((request, payload))
            .map_err(|_| anyhow!(tr("主机连接已断开")))
    }

    /// 请 kuaid 停下编号是 `id` 的请求（流不要了）。
    fn cancel(&self, id: u64) {
        let cancel = Request {
            id: 0,
            method: m::CANCEL.into(),
            params: json!({ "id": id }),
            bytes: 0,
        };
        let _ = self.send(cancel, Vec::new());
    }

    /// 订阅 `id` 再要一份整份：同一个编号再订一次，kuaid 不重复登记，只推现在的整份。连接还好好的，
    /// 不能就此结束订阅：上层当成断开去重连，又会沿用这条连接，再也收不到东西。
    fn renew(&self, id: u64) {
        let params = match self.subscribed.lock().unwrap().get_mut(&id) {
            Some(subscribed) => {
                subscribed.renewing = true;
                subscribed.params.clone()
            }
            None => return,
        };
        let request = Request {
            id,
            method: m::EVENTS_SUBSCRIBE.into(),
            params,
            bytes: 0,
        };
        let _ = self.send(request, Vec::new());
    }

    /// kuaid 替主机上的 git、替连主机的 ssh 要密码、口令、确认主机密钥：在另一个线程里问用户（要等
    /// 用户填），再把回答发回去。
    fn ask(self: &Arc<Self>, mut ask: Ask) {
        if let Some(form) = ask.form.take() {
            return self.ask_form(ask, *form);
        }
        // 连主机、测试连接、转发端口途中问的：写明是替哪台问的；连主机时目标主机的回答记下，连上
        // 以后问要不要存
        let (host, typed) = match self.pending.lock().unwrap().get(&ask.request) {
            Some(Pending::Dial(dial)) => dial.asker(ask.server.as_deref()),
            Some(Pending::Forward(_, names)) => (names.of(ask.server.as_deref()), None),
            _ => (None, None),
        };
        // `~/.ssh/config` 里的跳板机问的：名单里没有，照提示里的名字写
        let host = host.or_else(|| {
            let name = (ask.host.clone()).filter(|_| ask.kind != AskKind::HostKey)?;
            Some(PromptHost { name, jump: true })
        });
        let inner = Arc::downgrade(self);
        std::thread::spawn(move || {
            let answer = crate::prompt_handler()
                .and_then(|handler| handler(&ask.prompt, host.as_ref(), ask.retry));
            if let (Some(answer), Some(typed)) = (&answer, typed)
                && let Some(kind) = crate::login_secret(&ask.prompt)
            {
                *typed.lock().unwrap() = Some((kind, answer.clone()));
            }
            if let Some(inner) = inner.upgrade() {
                inner.answer(ask.id, answer);
            }
        });
    }

    /// 回答提问 `id`；None 是取消。
    pub(crate) fn answer(&self, id: u64, answer: Option<String>) {
        let reply = Request {
            id: 0,
            method: m::ANSWER.into(),
            params: json!({ "id": id, "answer": answer }),
            bytes: 0,
        };
        let _ = self.send(reply, Vec::new());
    }

    /// 插件要人填的交给界面（[`crate::init_forms`]）；没有界面的当取消。
    fn ask_form(self: &Arc<Self>, ask: Ask, form: AskForm) {
        let Some(handler) = crate::plugin::form_handler() else {
            return self.answer(ask.id, None);
        };
        // 那件事已经不等了（取消了）：不弹。不知道是哪件的（编号 0）照弹
        if ask.request != 0 && !self.pending.lock().unwrap().contains_key(&ask.request) {
            return self.answer(ask.id, None);
        }
        self.forms.lock().unwrap().insert(ask.request);
        handler(FormEvent::Ask(FormAsk {
            form,
            owner: self.owner(ask.request),
            server: ask.server.unwrap_or_default(),
            machine: self.machine.lock().unwrap().clone(),
            inner: Arc::downgrade(self),
            id: ask.id,
        }));
    }

    fn owner(&self, request: u64) -> FormOwner {
        FormOwner {
            conn: std::ptr::from_ref(self) as usize,
            request,
        }
    }

    /// 请求 `id` 结束了：它名下还没答的表单收起来。
    fn end_forms(&self, id: u64) {
        if self.forms.lock().unwrap().remove(&id)
            && let Some(handler) = crate::plugin::form_handler()
        {
            handler(FormEvent::End(self.owner(id)));
        }
    }

    /// 把一条响应交给等它的 future 或流。
    fn dispatch(self: &Arc<Self>, mut response: Response, payload: Vec<u8>) {
        if let Some(ask) = response.ask.take() {
            return self.ask(ask);
        }
        // 通到别的主机的连接（[`Connection::connect_host`]）：那头断了，本机的 kuaid 回一条编号为 0
        // 的错误（原因）再挂断
        if response.id == 0
            && let Some(error) = response.error.take()
        {
            return self.fail_all(error.message);
        }
        let mut pending = self.pending.lock().unwrap();
        if response.chunk {
            // 终端那一头取得太慢（见 [`TermItem::Lagging`]）：不再收，告诉 kuaid 别发了
            let mut lagging = false;
            // 订阅推来的：先看是不是整份，是不是还在等再要的整份
            let mut applied = Applied::Fine;
            let subscribed = self
                .subscribed
                .lock()
                .unwrap()
                .get(&response.id)
                .map(|s| s.renewing);
            let pushed = subscribed.map(|_| event(&mut response));
            let whole = matches!(&pushed, Some(Ok(event)) if event.snapshot.is_some());
            if subscribed == Some(true) {
                if matches!(&pushed, Some(Ok(_))) && !whole {
                    return;
                }
                if let Some(subscribed) = self.subscribed.lock().unwrap().get_mut(&response.id) {
                    subscribed.renewing = false;
                }
            }
            // 再要来的也读不懂：和整份读不了一样，不一直要
            let whole = whole || subscribed == Some(true);
            let pushed = pushed.unwrap_or_else(|| Err(anyhow!(tr("常驻进程返回的结果格式错误"))));
            // 连主机的进度：放了锁再报
            let mut staged: Option<(StageHandler, usize)> = None;
            match pending.get_mut(&response.id) {
                Some(Pending::Dial(dial)) => {
                    let event = (response.result.take())
                        .and_then(|event| serde_json::from_value::<HostEvent>(event).ok())
                        .unwrap_or_default();
                    if event.installing {
                        dial.installing.store(true, Ordering::Relaxed);
                    }
                    staged = dial.on_stage.clone().zip(event.stage);
                }
                Some(Pending::Stream(tx)) => {
                    let item = if response.err {
                        StreamItem::Progress(payload)
                    } else {
                        StreamItem::Chunk(payload)
                    };
                    let _ = tx.unbounded_send(Ok(item));
                }
                Some(Pending::Watch(tx)) => {
                    let _ = tx.unbounded_send(());
                }
                Some(Pending::Term(tx, backlog)) => {
                    // 流的第一条带着会话的编号；带 `marks` 的是发出去的消息；其余的是输出
                    let item = match response.result.take() {
                        Some(marks) if marks.get("marks").is_some() => {
                            serde_json::from_value::<TermMarks>(marks)
                                .map(|marks| TermItem::Marks(marks.marks))
                                .context(tr("常驻进程返回的结果格式错误"))
                        }
                        Some(mut ssh) if ssh.get("ssh").is_some() => {
                            serde_json::from_value(ssh["ssh"].take())
                                .map(TermItem::Ssh)
                                .context(tr("常驻进程返回的结果格式错误"))
                        }
                        Some(opened) => serde_json::from_value::<TermOpened>(opened)
                            .map(|opened| TermItem::Opened {
                                term: opened.term,
                                created: opened.created,
                                restore: opened.restore,
                            })
                            .context(tr("常驻进程返回的结果格式错误")),
                        None if backlog.add(payload.len()) => Ok(TermItem::Output(payload)),
                        // 发一个过去叫醒取的那一头，它看到落后了就不再取积着的
                        None => {
                            lagging = true;
                            Ok(TermItem::Lagging)
                        }
                    };
                    let _ = tx.unbounded_send(item);
                }
                Some(Pending::State(tx, feed)) => {
                    let store = pushed.and_then(|e| feed.apply(e).cloned());
                    applied = deliver(tx, store, whole);
                }
                Some(Pending::TermList(tx, items)) => {
                    let list = pushed.and_then(|e| items.apply(e)).and_then(|()| {
                        let here = self.here.load(Ordering::Acquire);
                        items.note_programs(&self.machine.lock().unwrap(), here);
                        sessions(items)
                    });
                    applied = deliver(tx, list, whole);
                }
                Some(Pending::Archives(tx, items)) => {
                    let list = pushed
                        .and_then(|e| items.apply(e))
                        .and_then(|()| items.list("archive"));
                    applied = deliver(tx, list, whole);
                }
                Some(Pending::Tasks(tx, items, root)) => {
                    let file = pushed
                        .and_then(|e| items.apply(e))
                        .and_then(|()| task_file(items, *root));
                    applied = deliver(tx, file, whole);
                }
                Some(Pending::Agent(tx)) => {
                    if let Some(mut result) = response.result.take() {
                        let _ = tx.unbounded_send(parsed(result["events"].take()));
                    }
                }
                Some(Pending::Copy(tx)) => {
                    if let Some(step) = response.result.take() {
                        let _ = tx.unbounded_send(parsed(step).map(crate::CopyItem::Progress));
                    }
                }
                Some(Pending::Forward(tx, _)) => {
                    // 不带端口的是途中的进度（`host.forward` 经跳板机时），不算
                    let port = (response.result.as_mut())
                        .and_then(|opened| opened.get_mut("port"))
                        .map(Value::take);
                    if let Some(port) = port {
                        let _ = tx.unbounded_send(parsed(port));
                    }
                }
                Some(Pending::Load(tx)) => {
                    if let Some(load) = response.result.take() {
                        let _ = tx.unbounded_send(Ok(load));
                    }
                }
                Some(Pending::Repo(tx, items)) => {
                    let snapshot = pushed
                        .and_then(|e| items.apply(e))
                        .and_then(|()| Snapshot::from_items(items));
                    applied = deliver(tx, snapshot, whole);
                }
                Some(Pending::Operation(tx)) => {
                    if let Some(now) = response.result.take() {
                        let _ = tx.unbounded_send(parsed(now));
                    }
                }
                Some(Pending::Work(tx)) => {
                    let progress = (response.result.as_mut())
                        .and_then(|chunk| chunk.get_mut("progress"))
                        .map(Value::take);
                    if let Some(progress) = progress {
                        let _ = tx.unbounded_send(parsed(progress).map(WorkItem::Progress));
                    }
                }
                _ => {}
            }
            let stop = lagging || matches!(applied, Applied::Broken);
            if stop {
                pending.remove(&response.id);
                self.subscribed.lock().unwrap().remove(&response.id);
            }
            drop(pending);
            if stop {
                self.cancel(response.id);
            } else if matches!(applied, Applied::Renew) {
                self.renew(response.id);
            }
            if let Some((on_stage, stage)) = staged {
                on_stage(stage);
            }
            return;
        }
        // 找不到说明已经取消了
        let Some(waiter) = pending.remove(&response.id) else {
            return;
        };
        self.subscribed.lock().unwrap().remove(&response.id);
        drop(pending);
        self.end_forms(response.id);
        let outcome = match response.error {
            Some(err) => Err(anyhow::Error::from(err)),
            None => Ok(response.result.unwrap_or(Value::Null)),
        };
        match waiter {
            Pending::Call(tx) => {
                let _ = tx.send(outcome.map(|result| (result, payload)));
            }
            Pending::Stream(tx) => {
                let item = outcome.and_then(|result| {
                    let result: GitResult =
                        serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
                    Ok(StreamItem::Done(GitOutput {
                        code: result.code,
                        stdout: Vec::new(),
                        stderr: result.stderr,
                        elapsed: Duration::from_millis(result.ms),
                    }))
                });
                let _ = tx.unbounded_send(item);
            }
            // 监听只会以出错结束（比如目录不存在）：丢弃 tx，流结束
            Pending::Watch(_) => {}
            Pending::Term(tx, _) => {
                let item = outcome.and_then(|result| {
                    let exit: TermExit =
                        serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
                    Ok(TermItem::Exited(exit.exit))
                });
                let _ = tx.unbounded_send(item);
            }
            // 订阅只会以出错结束
            Pending::State(tx, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::TermList(tx, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Archives(tx, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Tasks(tx, _, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Agent(tx) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Copy(tx) => {
                let item = outcome.map(|result| crate::CopyItem::Done {
                    files: result["files"].as_u64().unwrap_or(0) as u32,
                    bytes: result["bytes"].as_u64().unwrap_or(0),
                });
                let _ = tx.unbounded_send(item);
            }
            // 正常结束（ssh 退出了）不带话：流到头就是
            Pending::Forward(tx, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Load(tx) => {
                let end = outcome.and_then(|end| match end["supported"] {
                    Value::Bool(false) => Err(crate::Unsupported.into()),
                    _ => Ok(()),
                });
                if let Err(err) = end {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Dial(dial) => {
                let _ = dial.done.send(outcome);
            }
            Pending::Repo(tx, _) => {
                if let Err(err) = outcome {
                    let _ = tx.unbounded_send(Err(err));
                }
            }
            Pending::Operation(tx) => {
                let _ = tx.unbounded_send(outcome.and_then(parsed));
            }
            Pending::Work(tx) => {
                let _ = tx.unbounded_send(outcome.map(WorkItem::Done));
            }
        }
    }

    /// 连接断了：所有等待中的请求都以错误结束。
    fn fail_all(&self, reason: String) {
        self.alive.store(false, Ordering::Release);
        // 先关掉发送：之后的请求在发的时候就失败（`send` 报连接已关闭），不会登记进等待表以后再也
        // 等不到回答（原来读的那头退出了、写的那头还开着，新请求能照样发出去、一直等着）。写的线程也
        // 跟着退出，关掉 ssh 的标准输入
        self.outgoing.lock().unwrap().take();
        let tail = self.stderr.tail.lock().unwrap().trim().to_string();
        let message = if tail.is_empty() {
            reason
        } else {
            tf!("{reason}：{tail}", reason, tail)
        };
        let asked: Vec<u64> = self.forms.lock().unwrap().iter().copied().collect();
        for id in asked {
            self.end_forms(id);
        }
        self.subscribed.lock().unwrap().clear();
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            match waiter {
                Pending::Call(tx) => {
                    let _ = tx.send(Err(anyhow!(message.clone())));
                }
                Pending::Stream(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Term(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::State(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::TermList(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Archives(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Tasks(tx, _, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Agent(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Copy(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Forward(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Load(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Dial(dial) => {
                    let _ = dial.done.send(Err(anyhow!(message.clone())));
                }
                Pending::Repo(tx, _) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Operation(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Work(tx) => {
                    let _ = tx.unbounded_send(Err(anyhow!(message.clone())));
                }
                Pending::Watch(_) => {}
            }
        }
    }
}

/// future 或流被丢弃时，如果请求还没完成，就从等待表里拿掉并通知 kuaid 杀掉 git。
struct CancelOnDrop {
    inner: Weak<Inner>,
    id: u64,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let was_pending = inner.pending.lock().unwrap().remove(&self.id).is_some();
        inner.subscribed.lock().unwrap().remove(&self.id);
        if was_pending {
            inner.cancel(self.id);
        }
        inner.end_forms(self.id);
    }
}

/// 在接好的管子上和 kuaid 握手，开始收发。`remote`：管子接的是主机上执行启动脚本的那条命令
/// （[`Connection::connect_external`]），值是给人看的主机名：先跳过启动脚本打的标记之前的输出；
/// 为空是这台电脑上直接起的转接程序。
fn start(pipes: Pipes, remote: Option<&str>) -> Result<(Arc<Inner>, Hello)> {
    let Pipes {
        mut stdin,
        stdout,
        stderr,
        link,
    } = pipes;
    let stderr = collect_stderr(stderr);
    let deadline = Deadline::start(link.clone(), HANDSHAKE_TIMEOUT);
    let destination = match remote {
        Some(name) => name.to_string(),
        None => tr("本机 kuaid").to_string(),
    };
    // 连不上：等它退出（读线程可能还没把最后的报错收齐），按超时还是失败报，带上它最后说的话
    let failed = |deadline: &Deadline| {
        let _ = link.wait();
        std::thread::sleep(Duration::from_millis(50));
        let hint = match deadline.timed_out() {
            true => tr("连接超时"),
            false => tr("连接失败"),
        };
        let reason = tf!("无法连接 {destination}：{hint}", destination, hint);
        let tail = stderr.tail();
        match tail.is_empty() {
            true => anyhow!("{reason}"),
            false => anyhow!("{}", tf!("{reason}：{tail}", reason, tail)),
        }
    };
    let hello = Request {
        id: 0,
        method: m::HELLO.into(),
        params: json!(HelloAsk {
            api: protocol::API,
            client: fr_core::offers::Client::hello(),
            lang: fr_core::i18n::lang().code().into(),
            ..Default::default()
        }),
        bytes: 0,
    };
    let mut first = Vec::new();
    let _ = protocol::write_message(&mut first, &hello, &[]);
    let _ = stdin.write_all(&first).and_then(|()| stdin.flush());

    let mut reader: BufReader<Box<dyn Read + Send>> = BufReader::with_capacity(1 << 20, stdout);
    // 主机上的启动脚本：标记之前是登录时打印的东西（`.bashrc` 之类），跳过；没有 kuaid 的不装
    // （手机上没有安装包），请用户用电脑连一次（写法同本机 kuaid 拨号时，见 `kuaid` 的 `dial`）
    if remote.is_some() {
        loop {
            let Some(line) = protocol::read_greeting(&mut reader).unwrap_or_default() else {
                return Err(failed(&deadline));
            };
            if line == START_MARKER {
                break;
            }
            if line.starts_with(MISSING_MARKER) {
                link.kill();
                bail!(
                    "{}",
                    tr("主机上未安装 kuaid。请先用电脑上的 Kuai 连接此主机。")
                );
            }
        }
    }
    let response = match protocol::read_message::<_, Response>(&mut reader) {
        Ok(Some((response, _))) => response,
        Err(err) if !deadline.timed_out() => return Err(err),
        // 读到头了（转接程序退出了），或者期限到了、它被结束了
        Ok(None) | Err(_) => return Err(failed(&deadline)),
    };
    drop(deadline);
    match response.error {
        Some(err) if err.is_closed() => bail!(err),
        Some(err) => bail!("{}", tf!("常驻进程握手失败：{err}", err)),
        None => {}
    }
    let hello: Hello = serde_json::from_value(response.result.unwrap_or_default())
        .context(tr("常驻进程握手响应格式错误"))?;
    let (tx, rx) = std::sync::mpsc::channel::<(Request, Vec<u8>)>();
    let inner = Arc::new(Inner {
        outgoing: Mutex::new(Some(tx)),
        pending: Mutex::default(),
        subscribed: Mutex::default(),
        forms: Mutex::default(),
        machine: Mutex::new(hello.machine.clone()),
        here: AtomicBool::new(remote.is_none()),
        next_id: AtomicU64::new(1),
        alive: AtomicBool::new(true),
        link,
        stderr,
    });
    // 这台主机上插件带来的程序、哪些程序能开成对话：各端都从这里连，在这里记下
    inner.note_programs(&hello.programs);
    LIVE.lock().unwrap().push(Arc::downgrade(&inner));
    let writer_inner = Arc::downgrade(&inner);
    std::thread::Builder::new()
        .name("fr-kuaid-writer".into())
        .spawn(move || {
            let mut writer = BufWriter::with_capacity(1 << 16, stdin);
            while let Ok((request, payload)) = rx.recv() {
                if protocol::write_message(&mut writer, &request, &payload).is_err() {
                    // 写不进去了：在等回答的、之后要发的都不会有结果，一起结束，不等读的那头发现
                    if let Some(inner) = writer_inner.upgrade() {
                        inner.fail_all(tr("主机连接已断开").to_string());
                    }
                    break;
                }
            }
            // 通道关了（连接被丢弃）：退出时关掉转接程序的标准输入
        })?;
    let weak = Arc::downgrade(&inner);
    std::thread::Builder::new()
        .name("fr-kuaid-reader".into())
        .spawn(move || read_loop(weak, reader))?;
    Ok((inner, hello))
}

/// 开着的连接：中途换了界面语言时逐个告诉 kuaid（[`relang`]）。
static LIVE: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());

/// 界面中途换了语言：开着的连接都发 `lang.set`（不等回答），kuaid 之后在这些连接上写的话照新的语言。
/// 不认得它的旧 kuaid 回「未知方法」，没人等，丢掉。
pub fn relang(lang: &str) {
    let mut live = LIVE.lock().unwrap();
    live.retain(|weak| weak.strong_count() > 0);
    for inner in live.iter().filter_map(Weak::upgrade) {
        let request = Request {
            id: inner.next_id(),
            method: m::LANG_SET.into(),
            params: json!({ "lang": lang }),
            bytes: 0,
        };
        let _ = inner.send(request, Vec::new());
    }
}

fn read_loop(inner: Weak<Inner>, mut reader: BufReader<Box<dyn Read + Send>>) {
    let reason = loop {
        match protocol::read_message::<_, Response>(&mut reader) {
            Ok(Some((response, payload))) => match inner.upgrade() {
                Some(inner) => inner.dispatch(response, payload),
                None => return,
            },
            Ok(None) => break tr("主机连接已断开").to_string(),
            Err(err) => break tf!("主机连接出错：{err}", err = format!("{:#}", err)),
        }
    };
    if let Some(inner) = inner.upgrade() {
        inner.fail_all(reason);
    }
}

/// 转接程序的标准错误：留最后一段，连接失败、断开时拿来提示。
#[derive(Default)]
struct StderrLog {
    tail: Mutex<String>,
}

impl StderrLog {
    fn line(&self, line: &str) {
        let mut tail = self.tail.lock().unwrap();
        tail.push_str(&plain(line.trim_end_matches('\r')));
        tail.push('\n');
        if tail.len() > STDERR_TAIL {
            let mut cut = tail.len() - STDERR_TAIL;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }

    /// 最后一段，去掉首尾空白。
    fn tail(&self) -> String {
        self.tail.lock().unwrap().trim().to_string()
    }
}

/// 去掉终端的控制序列（PowerShell 的报错带颜色）：报错里给人看的只留字。
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        // CSI：ESC [ 参数 … 结尾的字母
        if chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// 在后台读转接程序的标准错误，一行一行地记（见 [`StderrLog`]）。
fn collect_stderr(mut stderr: impl Read + Send + 'static) -> Arc<StderrLog> {
    let log = Arc::new(StderrLog::default());
    let sink = log.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            let n = stderr.read(&mut buf).unwrap_or(0);
            pending.extend_from_slice(&buf[..n]);
            while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                sink.line(String::from_utf8_lossy(&line[..end]).as_ref());
            }
            // 读完了，或者一直没有换行（不是一行一行的报错）：有多少记多少
            if (n == 0 || pending.len() > STDERR_TAIL) && !pending.is_empty() {
                sink.line(String::from_utf8_lossy(&pending).as_ref());
                pending.clear();
            }
            if n == 0 {
                break;
            }
        }
    });
    log
}

/// 从起转接程序到和 kuaid 握手完最多等这么久
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// 握手的期限：到了还没握手完就结束转接程序，算超时。
struct Deadline {
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

impl Deadline {
    fn start(link: Arc<Link>, limit: Duration) -> Deadline {
        let done = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let (stop, flag) = (done.clone(), timed_out.clone());
        std::thread::spawn(move || {
            let step = Duration::from_millis(200);
            let mut waited = Duration::ZERO;
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(step);
                waited += step;
                if waited > limit && !stop.load(Ordering::Acquire) {
                    flag.store(true, Ordering::Release);
                    link.kill();
                    return;
                }
            }
        });
        Deadline { done, timed_out }
    }

    fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Acquire)
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

fn jump_ask(host: &str) -> fr_core::pair::SshJump {
    fr_core::pair::SshJump {
        host: host.to_string(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::protocol::{ApiError, ErrorCode};

    /// 来要的取消了、没等到结果，连接的线程后来失败了：下一个来要的该重新连。
    #[test]
    fn 没人等到的那次连接_有了结果就不算还在连() {
        let (tx, rx) = oneshot::channel::<Result<(), Unready>>();
        let connecting = async move { rx.await.unwrap() }.boxed().shared();
        assert!(settled(&connecting).is_none());
        tx.send(Err(Unready::new("连不上"))).unwrap();
        assert_eq!(settled(&connecting), Some(Err(Unready::new("连不上"))));
    }

    #[test]
    fn 主机的报错去掉颜色() {
        let log = StderrLog::default();
        log.line("\x1b[31;1msh: \x1b[31;1mThe term 'sh' is not recognized.\x1b[0m\r");
        log.line("plain 中文");
        assert_eq!(
            log.tail(),
            "sh: The term 'sh' is not recognized.\nplain 中文"
        );
    }

    #[test]
    fn 要人来处理的登录失败() {
        let failure = |ssh: &str, denied: bool| LoginFailure {
            at: FailedAt::Login,
            ssh: ssh.into(),
            reason: String::new(),
            message: String::new(),
            denied,
        };
        assert!(failure("", true).needs_user());
        let changed =
            "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.";
        assert!(failure(changed, false).needs_user());
        assert!(failure("Host key verification failed.", false).needs_user());
        // 断网时的这些过一会儿再试就好
        for ssh in [
            "Connection timed out during banner exchange",
            "ssh: Could not resolve hostname example.com: No such host is known.",
            "connect to host 10.0.0.1 port 22: Network is unreachable",
            "connect to host 10.0.0.1 port 22: Connection refused",
        ] {
            assert!(!failure(ssh, false).needs_user(), "{ssh}");
        }
    }

    #[test]
    fn 本机_kuaid_报的登录失败换成_login_failure_别的原样() {
        let details = DialFailure {
            at: FailedAt::Jump(1),
            ssh: "user@host: Permission denied (publickey).".into(),
            reason: "登录被拒绝".into(),
            denied: true,
            unfetched: false,
        };
        let api = ApiError::new(ErrorCode::Failed, "无法登录跳板机 b").with_details(json!(details));
        let err = LoginFailure::of(api.into());
        let failure = login_failure(&err).expect("带着细节的是登录阶段的失败");
        assert_eq!(failure.at, FailedAt::Jump(1));
        assert_eq!(failure.ssh, details.ssh);
        assert_eq!(failure.reason, "登录被拒绝");
        assert!(failure.denied() && failure.needs_user());
        assert_eq!(err.to_string(), "无法登录跳板机 b");

        // 连不上的不用人来处理
        let refused = DialFailure {
            at: FailedAt::Login,
            ssh: "connect to host 10.0.0.1 port 22: Connection refused".into(),
            reason: "连接被拒绝".into(),
            denied: false,
            unfetched: false,
        };
        let api = ApiError::new(ErrorCode::Failed, "无法连接").with_details(json!(refused));
        let err = LoginFailure::of(api.into());
        let failure = login_failure(&err).unwrap();
        assert!(!failure.denied() && !failure.needs_user());

        // 不在登录阶段的（名单里没有、主机停用、装不上）原样：错误码还在
        let err = LoginFailure::of(ApiError::new(ErrorCode::NotFound, "未找到主机").into());
        assert!(login_failure(&err).is_none());
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::NotFound));
        let err = LoginFailure::of(anyhow!("主机连接已断开"));
        assert!(login_failure(&err).is_none());
        assert_eq!(err.to_string(), "主机连接已断开");
    }

    #[test]
    fn 连主机途中的提问_写明是哪台_目标主机的回答记下() {
        let (done, _result) = oneshot::channel();
        let dial = Dial {
            done,
            on_stage: None,
            installing: Arc::default(),
            names: Names {
                target: "s2".into(),
                name: Some("内网主机".into()),
                jumps: vec![
                    ("j1".into(), "入口".into()),
                    ("j2".into(), "内网跳板".into()),
                ],
            },
            typed: TypedSecret::default(),
        };
        // 跳板机问的：写明是哪台跳板机，回答不记（连上以后问要不要保存的只是目标主机的）
        let (host, typed) = dial.asker(Some("j2"));
        assert_eq!(host, Some(jump("内网跳板")));
        assert!(typed.is_none());
        // 目标主机问的：写明是哪台，回答记在这次连接上
        let (host, typed) = dial.asker(Some("s2"));
        assert_eq!(host, Some(target("内网主机")));
        let typed = typed.expect("目标主机的回答要记下");
        *typed.lock().unwrap() = Some((crate::PromptKind::Password, "pw".into()));
        assert_eq!(
            dial.typed.lock().unwrap().clone(),
            Some((crate::PromptKind::Password, "pw".to_string()))
        );
        // 没说是哪台、说的是别的主机：都不认
        for server in [None, Some("s9"), Some("")] {
            let (host, typed) = dial.asker(server);
            assert!(host.is_none() && typed.is_none(), "{server:?}");
        }
    }

    fn jump(name: &str) -> PromptHost {
        PromptHost {
            name: name.into(),
            jump: true,
        }
    }

    fn target(name: &str) -> PromptHost {
        PromptHost {
            name: name.into(),
            jump: false,
        }
    }

    /// 握手结果；`version` 拿来分清是谁答的。
    fn hello_of(version: &str) -> Hello {
        Hello {
            api: protocol::API,
            version: version.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            machine: format!("m-{version}"),
            ..Hello::default()
        }
    }

    /// 假的本机 kuaid，经内存里的管子说协议：头一个握手照答，之后的请求交给 `serve`（请求、回话用
    /// 的函数）。连接底下的「进程」是个马上就结束的子进程：连接只拿它来等、来结束。
    fn fake_kuaid(
        mut serve: impl FnMut(Request, &mut dyn FnMut(Response)) + Send + 'static,
    ) -> Connection {
        let (from_kuaid, to_client) = std::io::pipe().unwrap();
        let (from_client, to_kuaid) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(from_client);
            let mut writer = to_client;
            let mut reply = |response: Response| {
                let _ = protocol::write_message(&mut writer, &response, &[]);
            };
            while let Ok(Some((request, _))) = protocol::read_message::<_, Request>(&mut reader) {
                if request.id == 0 && request.method == m::HELLO {
                    reply(Response {
                        result: Some(json!(hello_of("local"))),
                        ..Response::default()
                    });
                    continue;
                }
                serve(request, &mut reply);
            }
        });
        let mut idle = Command::new(std::env::current_exe().unwrap());
        idle.arg("--list")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let pipes = Pipes {
            stdin: Box::new(to_kuaid),
            stdout: Box::new(from_kuaid),
            stderr: Box::new(std::io::empty()),
            link: Arc::new(Link::Process(Mutex::new(idle.spawn().unwrap()))),
        };
        let (inner, hello) = start(pipes, None).expect("和假的 kuaid 握手没成");
        Connection {
            destination: "本机 kuaid".into(),
            hello,
            connect_time: Duration::ZERO,
            installed: false,
            local: true,
            typed: TypedSecret::default(),
            inner,
        }
    }

    /// 握手时被拒绝的（窗口比常驻进程旧）：转接程序结束了，也有人收尸。
    #[cfg(target_os = "linux")]
    #[test]
    fn 握手没成_转接程序不留在进程表里() {
        let child = Command::new("sleep").arg("600").spawn().unwrap();
        let entry = PathBuf::from(format!("/proc/{}", child.id()));
        let refusal = Response {
            error: Some(ApiError::new(ErrorCode::Unsupported, "old")),
            ..Response::default()
        };
        let mut answer = Vec::new();
        protocol::write_message(&mut answer, &refusal, &[]).unwrap();
        let pipes = Pipes {
            stdin: Box::new(std::io::sink()),
            stdout: Box::new(std::io::Cursor::new(answer)),
            stderr: Box::new(std::io::empty()),
            link: Arc::new(Link::Process(Mutex::new(child))),
        };
        assert!(entry.exists());
        assert!(start(pipes, None).is_err());
        // 看着期限的线程也拿着它，过一会儿才放
        let since = std::time::Instant::now();
        while entry.exists() {
            assert!(since.elapsed() < Duration::from_secs(5), "还在进程表里");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 新版的 kuaid 推来这一版没有的改动：订阅不断，在原来的连接上再要一份整份接着收。
    #[test]
    fn 读不懂的改动_再要整份接着收_整份也读不懂才结束() {
        use futures::StreamExt as _;
        let store = |port: &str| {
            let mut store = Store::default();
            let ops = [Op::AddRepo { path: port.into() }];
            store.apply(&ops, false).unwrap();
            json!(store)
        };
        let mut asked = Vec::new();
        let mut rev = 0;
        let (seen, asks) = std::sync::mpsc::channel();
        let conn = fake_kuaid(move |request, reply| {
            if request.method != m::EVENTS_SUBSCRIBE {
                seen.send(request.method).unwrap();
                return;
            }
            asked.push((request.id, request.params));
            assert_eq!(asked[0], *asked.last().unwrap(), "照原样再订");
            seen.send(request.method).unwrap();
            let mut push = |what: &str, value: Value| {
                rev += 1;
                reply(Response {
                    id: request.id,
                    chunk: true,
                    result: Some(json!({ "topic": "state", "rev": rev, what: value })),
                    ..Response::default()
                });
            };
            match asked.len() {
                1 => {
                    push("snapshot", store("/srv/one"));
                    push(
                        "changes",
                        json!({ "ops": [{ "op": "only_in_the_new_version" }] }),
                    );
                    // 再要之前已经在路上的：不照做，也不再要一次
                    let ops = [Op::AddRepo {
                        path: "/srv/late".into(),
                    }];
                    push("changes", json!({ "ops": ops }));
                }
                2 => {
                    push("snapshot", store("/srv/two"));
                    push(
                        "changes",
                        json!({ "ops": [{ "op": "only_in_the_new_version" }] }),
                    );
                }
                _ => push("snapshot", json!({ "repos": 1 })),
            }
        });
        let mut updates = conn.state_watch();
        let list = within(
            async move {
                let mut list = Vec::new();
                while let Some(update) = updates.next().await {
                    let update = update.map(|store| store.repos);
                    let end = update.is_err();
                    list.push(update.ok());
                    if end {
                        break;
                    }
                }
                list
            }
            .boxed(),
        );
        let repos = |path: &str| Some(vec![path.to_string()]);
        assert_eq!(list, [repos("/srv/one"), repos("/srv/two"), None]);
        assert!(conn.is_alive());
        let asks: Vec<String> = (0..4)
            .map(|_| asks.recv_timeout(Duration::from_secs(10)).unwrap())
            .collect();
        assert_eq!(
            asks,
            [
                m::EVENTS_SUBSCRIBE,
                m::EVENTS_SUBSCRIBE,
                m::EVENTS_SUBSCRIBE,
                m::CANCEL
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 刚放好的程序_别的线程正在起子进程时也起得来() {
        let dir = std::env::temp_dir().join(format!("fr-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        Command::new("true").status().unwrap();
                    }
                });
            }
            let failed = (0..500).find_map(|round| {
                let dir = dir.join(round.to_string());
                crate::binaries::place(Path::new("/bin/true"), &dir, "true").unwrap();
                let run = launch(&mut Command::new(dir.join("true")));
                run.and_then(|mut run| run.wait()).err()
            });
            stop.store(true, Ordering::Relaxed);
            assert!(failed.is_none(), "{failed:?}");
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 手机那条路（调用方给连接底下那一段）：启动脚本走固定入口；标记前登录时打印的东西跳过，之后照常
    /// 握手；主机上没有 kuaid 时说明请用电脑连一次；标记出来以前就断了按连接失败报，带上主机名。
    #[test]
    fn 调用方给的连接_跳过标记前的输出_没有kuaid时说明() {
        struct Gone;
        impl ExternalLink for Gone {
            fn kill(&self) {}
            fn wait(&self) -> Option<i32> {
                Some(0)
            }
        }
        // 主机那头：先打 `before`，`answer` 时再像转接程序一样答握手
        let host = |before: &'static str, answer: bool| {
            let (from_host, to_client) = std::io::pipe().unwrap();
            let (from_client, to_host) = std::io::pipe().unwrap();
            std::thread::spawn(move || {
                let mut writer = to_client;
                let _ = writer.write_all(before.as_bytes());
                if !answer {
                    return;
                }
                let mut reader = BufReader::new(from_client);
                if let Ok(Some((request, _))) = protocol::read_message::<_, Request>(&mut reader) {
                    assert_eq!(request.method, m::HELLO);
                    let hello = Response {
                        result: Some(json!(hello_of("host"))),
                        ..Response::default()
                    };
                    let _ = protocol::write_message(&mut writer, &hello, &[]);
                }
            });
            move |script: &str| {
                assert!(script.contains("/.kuai/bin/kuai"), "{script}");
                Ok(ExternalPipes {
                    stdin: Box::new(to_host),
                    stdout: Box::new(from_host),
                    stderr: Box::new(std::io::empty()),
                    link: Box::new(Gone),
                })
            }
        };
        let script = fr_core::boot::entry_script_for(&fr_core::profile::Profile::Release);
        let conn = Connection::connect_external(
            "dev-server",
            &script,
            host("Welcome to Ubuntu\n\n上次登录：周四\nKUAID-START\n", true),
        )
        .expect("握手没成");
        assert_eq!(conn.hello.version, "host");
        assert!(!conn.local);
        let missing = |before| {
            let err = Connection::connect_external("dev-server", &script, host(before, false));
            format!("{:#}", err.err().unwrap())
        };
        let said = missing("KUAID-MISSING Linux x86_64\n");
        assert!(said.contains("Kuai"), "{said}");
        assert!(!said.starts_with("无法连接 dev-server"), "{said}");
        let said = missing("Permission denied (publickey)\n");
        assert!(said.starts_with("无法连接 dev-server"), "{said}");
    }

    /// 等一个 future，最多十秒：卡住了让测试失败，不一直挂着。
    fn within<T: Send + 'static>(future: BoxFuture<'static, T>) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(futures::executor::block_on(future));
        });
        rx.recv_timeout(Duration::from_secs(10)).expect("卡住了")
    }

    /// 测试里回答提问的函数（整个进程只能设一次）：记下问了什么、是哪台跳板机、是不是重问；提示里
    /// 带「取消」的不答，别的答 `答:<提示>`。
    fn prompts() -> &'static Mutex<Vec<(String, Option<PromptHost>, bool)>> {
        static ASKED: Mutex<Vec<(String, Option<PromptHost>, bool)>> = Mutex::new(Vec::new());
        let handler: crate::PromptHandler = Arc::new(|prompt, host, retry| {
            let asked = (prompt.to_string(), host.cloned(), retry);
            ASKED.lock().unwrap().push(asked);
            (!prompt.contains("取消")).then(|| format!("答:{prompt}"))
        });
        let _ = crate::PROMPT_HANDLER.set(handler);
        &ASKED
    }

    fn chunk(id: u64, event: HostEvent) -> Response {
        Response {
            id,
            chunk: true,
            result: Some(json!(event)),
            ..Response::default()
        }
    }

    fn done(id: u64, result: Value) -> Response {
        Response {
            id,
            result: Some(result),
            ..Response::default()
        }
    }

    fn asking(id: u64, request: u64, prompt: &str, server: &str, retry: bool) -> Response {
        Response {
            ask: Some(Ask {
                server: Some(server.into()),
                retry,
                ..Ask::new(id, request, prompt)
            }),
            ..Response::default()
        }
    }

    #[test]
    fn 通到名单里的主机_途中的进度和提问照办_连上以后是那台主机() {
        let asked = prompts();
        let (jump_prompt, target_prompt) = ("j@onward-jump's password: ", "u@onward's password: ");
        // 假的本机 kuaid：带 host 的握手先报登录上了跳板机，替跳板机、目标主机各问一句（目标主机的
        // 是答错了再问），答完说在装 kuaid，最后给那台主机的握手结果
        let requests = Arc::new(Mutex::new(Vec::<Request>::new()));
        let seen = requests.clone();
        let mut dial = 0;
        let conn = fake_kuaid(move |request, reply| {
            seen.lock().unwrap().push(request.clone());
            match request.method.as_str() {
                m::HELLO => {
                    dial = request.id;
                    reply(asking(11, dial, jump_prompt, "j1", false));
                }
                m::ANSWER if request.params["id"] == 11 => {
                    let stage = Some(1);
                    reply(chunk(
                        dial,
                        HostEvent {
                            stage,
                            ..HostEvent::default()
                        },
                    ));
                    reply(asking(12, dial, target_prompt, "s2", true));
                }
                m::ANSWER => {
                    let installing = true;
                    reply(chunk(
                        dial,
                        HostEvent {
                            installing,
                            ..HostEvent::default()
                        },
                    ));
                    reply(done(dial, json!(hello_of("remote"))));
                }
                m::PING => reply(done(request.id, json!({}))),
                _ => {}
            }
        });
        assert_eq!(conn.hello.version, "local");
        assert!(conn.local && conn.typed_secret().is_none());

        let stages = Arc::new(Mutex::new(Vec::new()));
        let log = stages.clone();
        let options = HostOptions {
            on_stage: Some(Arc::new(move |stage| log.lock().unwrap().push(stage))),
            name: Some("内网主机".into()),
            jumps: vec![("j1".into(), "入口".into())],
            ..HostOptions::default()
        };
        let conn = within(conn.onward("s2", options)).unwrap();
        // 连上以后是那台主机的：握手结果、名字，不再算本机；途中装了 kuaid
        assert_eq!(conn.hello.version, "remote");
        assert_eq!(conn.destination, "s2");
        assert!(!conn.local && conn.installed && conn.is_alive());
        assert_eq!(*stages.lock().unwrap(), vec![1]);
        // 提问：写明是哪台；目标主机的带着「答错了再问」，回答记在这条连接上
        let mine = |(prompt, ..): &&(String, Option<PromptHost>, bool)| {
            prompt == jump_prompt || prompt == target_prompt
        };
        let asked: Vec<_> = asked.lock().unwrap().iter().filter(mine).cloned().collect();
        assert_eq!(
            asked,
            vec![
                (jump_prompt.to_string(), Some(jump("入口")), false),
                (target_prompt.to_string(), Some(target("内网主机")), true),
            ]
        );
        assert_eq!(
            conn.typed_secret(),
            Some((crate::PromptKind::Password, format!("答:{target_prompt}")))
        );
        // 握手是个普通请求、带着主机；回答照编号发回去
        let sent = requests.lock().unwrap().clone();
        let hello: HelloAsk = serde_json::from_value(sent[0].params.clone()).unwrap();
        assert_ne!(sent[0].id, 0);
        assert_eq!((hello.host.as_str(), hello.quiet), ("s2", false));
        assert_eq!(hello.api, protocol::API);
        assert_eq!(
            sent[1].params,
            json!({ "id": 11, "answer": format!("答:{jump_prompt}") })
        );
        assert_eq!(
            sent[2].params,
            json!({ "id": 12, "answer": format!("答:{target_prompt}") })
        );
        // 之后这条连接上的请求照常
        within(conn.ping()).unwrap();
    }

    #[test]
    fn 通到主机时取消了提问_后台连接不许问_错误照原样() {
        let asked = prompts();
        let prompt = "u@onward-取消's password: ";
        let quiet = Arc::new(Mutex::new(Vec::new()));
        let seen = quiet.clone();
        let mut dial = 0;
        let conn = fake_kuaid(move |request, reply| match request.method.as_str() {
            m::HELLO => {
                let hello: HelloAsk = serde_json::from_value(request.params.clone()).unwrap();
                seen.lock().unwrap().push((hello.quiet, hello.redial));
                dial = request.id;
                reply(asking(21, dial, prompt, "s3", false));
            }
            // 取消了（回答是空的）：登录不了，报登录阶段的失败
            m::ANSWER => {
                assert_eq!(request.params, json!({ "id": 21, "answer": null }));
                let details = DialFailure {
                    at: FailedAt::Login,
                    ssh: "u@onward: Permission denied (password).".into(),
                    reason: "登录被拒绝".into(),
                    denied: true,
                    unfetched: false,
                };
                reply(Response {
                    id: dial,
                    error: Some(
                        ApiError::new(ErrorCode::Failed, "无法登录").with_details(json!(details)),
                    ),
                    ..Response::default()
                });
            }
            _ => {}
        });
        let options = HostOptions {
            quiet: true,
            redial: true,
            ..HostOptions::default()
        };
        let err = within(conn.onward("s3", options)).err().expect("登录不了");
        let failure = login_failure(&err).expect("登录阶段的失败");
        assert_eq!(failure.at, FailedAt::Login);
        assert!(failure.denied() && failure.needs_user());
        assert!(!local_trouble(&err));
        assert_eq!(err.to_string(), "无法登录");
        assert_eq!(*quiet.lock().unwrap(), vec![(true, true)]);
        let mine = |(asked, ..): &&(String, Option<PromptHost>, bool)| asked == prompt;
        assert_eq!(asked.lock().unwrap().iter().filter(mine).count(), 1);
    }

    #[test]
    fn 通到主机的连接_那头断了报出原因_之后的请求都失败() {
        let conn = fake_kuaid(|request, reply| match request.method.as_str() {
            m::HELLO => reply(done(request.id, json!(hello_of("remote")))),
            // 那头断了：本机的 kuaid 回一条编号为 0 的错误（原因）再挂断
            m::PING => reply(Response {
                error: Some(ApiError::new(ErrorCode::Failed, "主机 s2 的连接已断开")),
                ..Response::default()
            }),
            _ => {}
        });
        let conn = within(conn.onward("s2", HostOptions::default())).unwrap();
        assert!(!conn.installed && conn.typed_secret().is_none());
        let err = within(conn.ping()).unwrap_err();
        assert_eq!(err.to_string(), "主机 s2 的连接已断开");
        assert!(!conn.is_alive());
        assert!(within(conn.ping()).is_err());
    }

    #[test]
    fn 等握手时和本机_kuaid_的连接断了_算本机这一段的毛病_它回的错误不算() {
        // 没回握手就挂断（编号为 0 的错误：这条连接到头了）
        let conn = fake_kuaid(|request, reply| {
            if request.method == m::HELLO {
                reply(Response {
                    error: Some(ApiError::new(ErrorCode::Failed, "kuaid 正在退出")),
                    ..Response::default()
                });
            }
        });
        let err = within(conn.onward("s2", HostOptions::default()))
            .err()
            .expect("连不上");
        assert!(local_trouble(&err) && login_failure(&err).is_none());
        assert_eq!(err.to_string(), "kuaid 正在退出");

        // 它说不连（名单里没有这台）：不是本机这一段的毛病，也不是登录阶段的
        let conn = fake_kuaid(|request, reply| {
            if request.method == m::HELLO {
                reply(Response {
                    id: request.id,
                    error: Some(ApiError::new(ErrorCode::NotFound, "未找到主机 s9")),
                    ..Response::default()
                });
            }
        });
        let err = within(conn.onward("s9", HostOptions::default()))
            .err()
            .expect("连不上");
        assert!(!local_trouble(&err) && login_failure(&err).is_none());
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::NotFound));
    }

    #[test]
    fn 测试连接_带上填的密码和安装包_途中报进度_不等了就让_kuaid_停下() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut tests = 0;
        let conn = fake_kuaid(move |request, reply| {
            if request.method == m::HOST_TEST {
                tests += 1;
                // 头一次照答；第二次不答，等着被取消
                if tests == 1 {
                    let stage = Some(2);
                    reply(chunk(
                        request.id,
                        HostEvent {
                            stage,
                            ..HostEvent::default()
                        },
                    ));
                    let tested = HostTested {
                        os: "Linux".into(),
                        arch: "x86_64".into(),
                        supported: true,
                        arch_supported: true,
                        kuaid: Some(false),
                        git: Some("git version 2.43.0".into()),
                    };
                    reply(done(request.id, json!(tested)));
                }
            }
            let _ = tx.send(request);
        });
        let next = || {
            rx.recv_timeout(Duration::from_secs(10))
                .expect("没等到请求")
        };
        let server = Server {
            id: "s1".into(),
            name: "web".into(),
            destination: "user@example.com".into(),
            ..Server::default()
        };
        let stages = Arc::new(Mutex::new(Vec::new()));
        let log = stages.clone();
        let options = HostOptions {
            on_stage: Some(Arc::new(move |stage| log.lock().unwrap().push(stage))),
            bundle: Some(Bundle {
                build: "1.0.0-test".into(),
                kits: Vec::new(),
            }),
            ..HostOptions::default()
        };
        let given = TestSecret::Given("pw".into());
        let tested = within(conn.host_test(&server, &given, &options)).unwrap();
        assert_eq!((tested.os.as_str(), tested.kuaid), ("Linux", Some(false)));
        assert_eq!(tested.git.as_deref(), Some("git version 2.43.0"));
        assert_eq!(*stages.lock().unwrap(), vec![2]);
        let asked = next();
        let test: HostTest = serde_json::from_value(asked.params).unwrap();
        assert_eq!(test.server, server);
        assert_eq!((test.secret.as_deref(), test.no_saved), (Some("pw"), false));
        assert_eq!(test.bundle, options.bundle);
        // 用它知道的：密码不带，也不说「不用存着的」。不等了（丢弃 future）：发取消，带着那个请求的
        // 编号
        let testing = conn.host_test(&server, &TestSecret::Known, &options);
        let asked = next();
        assert_eq!(asked.method, m::HOST_TEST);
        assert!(asked.params.get("secret").is_none() && asked.params.get("no_saved").is_none());
        drop(testing);
        let cancel = next();
        assert_eq!((cancel.id, cancel.method.as_str()), (0, m::CANCEL));
        assert_eq!(cancel.params, json!({ "id": asked.id }));

        // 知道的也不用：密码不带，说「不用存着的」。这条连接照常
        let testing = conn.host_test(&server, &TestSecret::Ask, &options);
        let asked = next();
        assert!(asked.params.get("secret").is_none());
        assert_eq!(asked.params["no_saved"], json!(true));
        drop(testing);
        assert_eq!(next().method, m::CANCEL);
        assert!(conn.is_alive());
    }

    #[test]
    fn 转发主机的端口_途中的进度不算_提问写明是哪台跳板机_出错和不要了都停() {
        use futures::StreamExt as _;
        let asked = prompts();
        let jump_prompt = "j@forward-jump's password: ";
        let (tx, rx) = std::sync::mpsc::channel();
        let (mut forwards, mut open) = (0, 0);
        let opened = |id: u64, port: u16| {
            let port = Some(port);
            chunk(
                id,
                HostEvent {
                    port,
                    ..HostEvent::default()
                },
            )
        };
        let failed = |id: u64, code: ErrorCode, message: &str| Response {
            id,
            error: Some(ApiError::new(code, message)),
            ..Response::default()
        };
        let conn = fake_kuaid(move |request, reply| {
            match request.method.as_str() {
                m::HOST_FORWARD => {
                    forwards += 1;
                    open = request.id;
                    match forwards {
                        // 头一条：先替跳板机问一句
                        1 => reply(asking(31, open, jump_prompt, "j1", false)),
                        // 第二条：开起来就不动了，等着被取消
                        2 => reply(opened(open, 9000)),
                        // 第三条：点名要的端口被占着
                        _ => reply(failed(open, ErrorCode::Conflict, "端口 8080 已被占用")),
                    }
                }
                // 答了：报登录上了跳板机，开起来，过后名单里这台主机改了、断开
                m::ANSWER => {
                    let stage = Some(1);
                    reply(chunk(
                        open,
                        HostEvent {
                            stage,
                            ..HostEvent::default()
                        },
                    ));
                    reply(opened(open, 8080));
                    reply(failed(open, ErrorCode::Failed, "主机设置已更改，已断开"));
                }
                _ => {}
            }
            let _ = tx.send(request);
        });
        let next = || {
            rx.recv_timeout(Duration::from_secs(10))
                .expect("没等到请求")
        };
        let ask = HostForward {
            host: "s2".into(),
            port: 3000,
            listen: Some(8080),
            strict: true,
            ..HostForward::default()
        };
        let jumps = [("j1".to_string(), "入口".to_string())];
        let stream = conn.host_forward(&ask, Some("内网主机"), &jumps);
        let items = within(stream.collect::<Vec<_>>().boxed());
        // 只带进度的那块不算一项；端口、断开的原因各一项，然后到头
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(*items[0].as_ref().unwrap(), 8080);
        let err = items[1].as_ref().unwrap_err();
        assert_eq!(err.to_string(), "主机设置已更改，已断开");
        let sent = next();
        assert_eq!(sent.method, m::HOST_FORWARD);
        assert_eq!(
            serde_json::from_value::<HostForward>(sent.params).unwrap(),
            ask
        );
        assert_eq!(
            next().params,
            json!({ "id": 31, "answer": format!("答:{jump_prompt}") })
        );
        let mine = |(prompt, ..): &&(String, Option<PromptHost>, bool)| prompt == jump_prompt;
        let asked: Vec<_> = asked.lock().unwrap().iter().filter(mine).cloned().collect();
        assert_eq!(
            asked,
            vec![(jump_prompt.to_string(), Some(jump("入口")), false)]
        );

        // 开起来了、不要了（丢弃流）：发取消，带着那个请求的编号
        let ask = HostForward {
            host: "s2".into(),
            port: 3000,
            ..HostForward::default()
        };
        let mut stream = conn.host_forward(&ask, None, &[]);
        let sent = next();
        assert!(sent.params.get("listen").is_none() && sent.params.get("strict").is_none());
        let (port, stream) = within(async move { (stream.next().await, stream) }.boxed());
        assert_eq!(port.unwrap().unwrap(), 9000);
        drop(stream);
        let cancel = next();
        assert_eq!((cancel.id, cancel.method.as_str()), (0, m::CANCEL));
        assert_eq!(cancel.params, json!({ "id": sent.id }));

        // 开不起来：错误原样（带着错误码），流到头
        let items = within(
            conn.host_forward(&ask, None, &[])
                .collect::<Vec<_>>()
                .boxed(),
        );
        assert_eq!(items.len(), 1, "{items:?}");
        let err = items[0].as_ref().unwrap_err();
        assert_eq!(ApiError::code_of(err), Some(ErrorCode::Conflict));
        assert!(conn.is_alive());
    }

    #[test]
    fn 插件做一件事_进度和结果_途中的表单交给界面_不做了就收起来() {
        use futures::StreamExt as _;
        // 表单都交到这里（整个进程只能设一次）
        static FORMS: Mutex<Vec<FormEvent>> = Mutex::new(Vec::new());
        crate::init_forms(|event| FORMS.lock().unwrap().push(event));
        let taken = |count: usize| {
            for _ in 0..500 {
                if FORMS.lock().unwrap().len() >= count {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            std::mem::take(&mut *FORMS.lock().unwrap())
        };
        let (tx, sent) = std::sync::mpsc::channel::<Request>();
        let mut work = 0;
        let conn = fake_kuaid(move |request, reply| {
            let _ = tx.send(request.clone());
            match request.method.as_str() {
                "plugin.view.action" => {
                    work = request.id;
                    reply(Response {
                        id: work,
                        chunk: true,
                        result: Some(
                            json!({ "progress": { "plugin": "a", "done": 1, "total": 4 } }),
                        ),
                        ..Response::default()
                    });
                    let mut ask = Ask::new(41, work, "验证码");
                    ask.form = Some(Box::new(AskForm {
                        plugin: "a".into(),
                        title: "验证码".into(),
                        ..AskForm::default()
                    }));
                    reply(Response {
                        ask: Some(ask),
                        ..Response::default()
                    });
                }
                m::ANSWER if request.params["answer"].is_string() => {
                    reply(done(work, json!({ "message": "好了" })));
                }
                _ => {}
            }
        });
        let next = || sent.recv_timeout(Duration::from_secs(10)).unwrap();

        // 要进度的写在参数里；进度、表单、结果依次来；答的是值的 JSON 文字
        let ask = fr_core::view::ActionAsk {
            view: "v1".into(),
            action: "go".into(),
            ..Default::default()
        };
        let mut stream = conn.plugin_view_action(&ask);
        assert_eq!(
            next().params,
            json!({ "view": "v1", "action": "go", "progress": true })
        );
        let (first, mut stream) = within(async move { (stream.next().await, stream) }.boxed());
        match first {
            Some(Ok(WorkItem::Progress(progress))) => {
                assert_eq!((progress.done, progress.total), (1, 4))
            }
            _ => panic!("先来的是进度"),
        }
        let mut events = taken(1);
        let Some(FormEvent::Ask(form)) = events.pop() else {
            panic!("要人填的没有交给界面");
        };
        assert_eq!(
            (form.form.title.as_str(), form.machine.as_str()),
            ("验证码", "m-local")
        );
        let owner = form.owner;
        form.answer(Some(r#"{"code":"12"}"#.into()));
        assert_eq!(
            next().params,
            json!({ "id": 41, "answer": r#"{"code":"12"}"# })
        );
        let (last, stream) = within(async move { (stream.next().await, stream) }.boxed());
        match last {
            Some(Ok(WorkItem::Done(value))) => {
                assert_eq!(crate::plugin_outcome(value).unwrap().message, "好了")
            }
            _ => panic!("最后是结果"),
        }
        // 做完了：这件事名下的都收起来
        assert!(matches!(taken(1)[..], [FormEvent::End(one)] if one == owner));
        drop(stream);

        // 不等了（丢弃）：发取消，名下的也收起来
        let stream = conn.plugin_view_action(&ask);
        assert_eq!(next().method, "plugin.view.action");
        let mut events = taken(1);
        let Some(FormEvent::Ask(form)) = events.pop() else {
            panic!("要人填的没有交给界面");
        };
        drop(stream);
        assert_eq!(next().method, m::CANCEL);
        assert!(matches!(taken(1)[..], [FormEvent::End(one)] if one == form.owner));
        form.answer(None);
        assert_eq!(next().params, json!({ "id": 41, "answer": null }));
    }
}
