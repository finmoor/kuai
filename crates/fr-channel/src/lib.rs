//! 仓库通道：界面只认 [`Channel`]，不区分本机仓库和服务器上的仓库。
//!
//! - 本机仓库：读（[`Channel::repo_log`] 这一组）、写（[`Channel::repo_write`]）都经本机的 kuaid
//!   （[`Connection::shared_local`]）。
//! - 主机上的仓库：交给主机上的 kuaid，由这台电脑的 kuaid 连过去，见 [`Connection`]。
//!
//! 调用都返回 future，不阻塞调用方；future 或流被丢弃时取消请求，对应的 git 进程会被杀掉。写不一样：
//! 丢弃只是不等了，照常做完。
//!
//! 服务器上的终端也开在 kuaid 里（[`Connection::term_open`]）：流被丢弃只是断开，里面的程序接着跑。
//! 往终端里发图片、文件：先传到服务器上（[`Connection::upload`]），再把路径贴进终端。
//!
//! 仓库目录里的文件（文件页）：[`Channel::fs_list`] 这一组。本机仓库直接读写磁盘，服务器上的交给
//! kuaid，做事的是同一份代码（`fr_core::files`），路径都相对仓库根。

mod binaries;
mod local;
mod plugin;
mod remote;
mod repo;
mod restore;

use fr_core::i18n::tr;
use fr_core::plugins::Opener;
use fr_core::protocol::method as m;
use fr_core::tf;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Result, bail};
use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::{FutureExt as _, Stream, StreamExt as _};
use serde_json::json;

pub use fr_core::askpass::PromptKind;
pub use fr_core::protocol::{
    ArchiveReason, Archived, DaemonStatus, DirEntry, DirListing, FsEntry, FsExpect, FsRotate,
    FsSpace, FsStat, FsWrite, FsWritten, Hello, HostTested, SecretKind, SecretStatus, SubRepos,
    TermInfo, TermMark,
};
pub use plugin::{
    ConnectItem, FormAsk, FormEvent, FormOwner, Work, WorkItem, connected as plugin_connected,
    finished as plugin_finished, init_forms, outcome as plugin_outcome,
};
#[cfg(unix)]
pub use remote::local_run_dir;
pub use remote::{
    Connection, ExternalLink, ExternalPipes, FailedAt, HostOptions, Kept, LocalTrouble,
    LoginFailure, StageHandler, TestSecret, TypedSecret, bundle, local_kuai_root, local_trouble,
    login_failure, relang,
};
pub use repo::{OperationStream, RepoStream};
pub use restore::Restore;

/// 一次 git 调用的结果。
#[derive(Debug, Clone, Default)]
pub struct GitOutput {
    /// 退出码；进程被杀掉时为空
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// git 运行了多久（远程时是服务器上的时间，不含传输）
    pub elapsed: Duration,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// 退出码为 0 时返回标准输出；否则把标准错误当作错误信息。
    pub fn ok(self) -> Result<Vec<u8>> {
        match self.code {
            Some(0) => Ok(self.stdout),
            Some(code) if self.stderr.is_empty() => bail!("{}", tf!("git 退出码 {code}", code)),
            Some(_) => bail!("{}", self.stderr),
            None => bail!(tr("git 已中止")),
        }
    }
}

/// 流式输出的一项：一块标准输出，一块标准错误（进度），或者最后的结果（此时 `stdout` 为空）。
pub enum StreamItem {
    Chunk(Vec<u8>),
    /// 标准错误的一块，只有 [`Channel::git_progress_with_input`] 会给
    Progress(Vec<u8>),
    Done(GitOutput),
}

/// git 的流式输出。丢弃时取消。
pub struct GitStream {
    rx: mpsc::UnboundedReceiver<Result<StreamItem>>,
    _cancel: Box<dyn Send>,
}

impl Stream for GitStream {
    type Item = Result<StreamItem>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 仓库的变化通知：工作区的文件、HEAD、暂存区或引用变了就来一项，不带内容。丢弃时停止监听。
/// 监听装不上、仓库目录被删掉或换成了另一个、连接断了，流就结束。
pub struct ChangeStream {
    rx: mpsc::UnboundedReceiver<()>,
    _cancel: Box<dyn Send>,
}

impl Stream for ChangeStream {
    type Item = ();

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<()>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 终端流里的一项。
pub enum TermItem {
    /// 流的第一项：会话的编号；`created` 为假说明接上的是已有的会话；`restore` 是后面还原屏幕的
    /// 输出分几段、各多少字节（见 [`fr_core::protocol::TermOpened::restore`]）
    Opened {
        term: String,
        created: bool,
        restore: Vec<u64>,
    },
    /// 程序的一块输出（接上已有会话时，开头几块是还原屏幕用的）
    Output(Vec<u8>),
    /// 这个会话记着的全部发出去的消息，从早到晚（接上时一次，之后每多一条一次）
    Marks(Vec<TermMark>),
    /// SSH 会话连到哪一步了（接上时一次，之后每变一次；结束前的那一次带着是怎么断的）
    Ssh(fr_core::protocol::SshBrief),
    /// 程序结束了：退出码
    Exited(Option<i32>),
    /// 取得太慢，积着没取走的输出超过了 [`TERM_BACKLOG`]：流到此为止，已经不从 kuaid 收了，积着的
    /// 也不要了。里面的程序接着跑，要接着看就按编号重新接（kuaid 先给一份现在的屏幕）
    Lagging,
}

/// 一个终端流里积着、还没取走的输出最多这么多字节，再多就不收了（见 [`TermItem::Lagging`]）。比接上
/// 时还原屏幕的那一段（往回翻的 2000 行连同样式）大得多：不会刚接上就因为它又落后
pub const TERM_BACKLOG: usize = 64 << 20;

/// 终端流里积着、还没取走的输出有多少（见 [`TERM_BACKLOG`]）：收的线程记上，取走时减掉。
#[derive(Default)]
pub(crate) struct Backlog {
    bytes: AtomicUsize,
    lagging: AtomicBool,
}

impl Backlog {
    /// 收到了 `len` 字节输出：加上它没超过上限就记上，返回 true；超过了就记下落后了，返回 false，
    /// 之后也都是 false。
    pub(crate) fn add(&self, len: usize) -> bool {
        if self.lagging() {
            return false;
        }
        if self.bytes.fetch_add(len, Ordering::AcqRel) + len > TERM_BACKLOG {
            self.lagging.store(true, Ordering::Release);
            return false;
        }
        true
    }

    fn take(&self, len: usize) {
        self.bytes.fetch_sub(len, Ordering::AcqRel);
    }

    fn lagging(&self) -> bool {
        self.lagging.load(Ordering::Acquire)
    }
}

/// 一个终端的输出。丢弃时从终端上断开，里面的程序接着跑。连接断了，流以一个错误结束；取得太慢，
/// 以 [`TermItem::Lagging`] 结束。
pub struct TermStream {
    rx: mpsc::UnboundedReceiver<Result<TermItem>>,
    backlog: Arc<Backlog>,
    /// [`TermItem::Lagging`] 给出去了，之后什么都没有
    ended: bool,
    _cancel: Box<dyn Send>,
}

impl TermStream {
    /// 不经 kuaid 的终端流：调用的地方往 `tx` 里送（一次给完的存下的画面，见 `fr_term` 的
    /// `TerminalView::replay`）。
    pub fn channel() -> (mpsc::UnboundedSender<Result<TermItem>>, TermStream) {
        let (tx, rx) = mpsc::unbounded();
        let stream = TermStream {
            rx,
            backlog: Arc::new(Backlog::default()),
            ended: false,
            _cancel: Box::new(()),
        };
        (tx, stream)
    }
}

impl Stream for TermStream {
    type Item = Result<TermItem>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.ended {
            return Poll::Ready(None);
        }
        // 落后了：积着的不用再取（重新接时 kuaid 给的是现在的屏幕）
        if self.backlog.lagging() {
            self.ended = true;
            return Poll::Ready(Some(Ok(TermItem::Lagging)));
        }
        let item = std::task::ready!(Pin::new(&mut self.rx).poll_next(cx));
        match &item {
            Some(Ok(TermItem::Output(bytes))) => self.backlog.take(bytes.len()),
            Some(Ok(TermItem::Lagging)) => self.ended = true,
            _ => {}
        }
        Poll::Ready(item)
    }
}

/// [`Connection::sftp_copy`] 的流里的一项。
#[derive(Debug, Clone)]
pub enum CopyItem {
    Progress(fr_core::protocol::SftpProgress),
    /// 传完了：几个文件、多少字节
    Done {
        files: u32,
        bytes: u64,
    },
}

/// 一次文件传输（见 [`Connection::sftp_copy`]）：进度一条条来，最后一条是结果或者错误。丢弃就是取消。
pub struct CopyStream {
    rx: mpsc::UnboundedReceiver<Result<CopyItem>>,
    _cancel: Box<dyn Send>,
}

impl Stream for CopyStream {
    type Item = Result<CopyItem>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 主机上的端口转到 kuaid 那台电脑上（[`Connection::host_forward`]）。开起来了来 kuaid 那边监听的端口，之后
/// 一直开着；出了错以一个错误结束，那边的 ssh 自己退出了就到头。丢弃就是停下。
pub struct ForwardStream {
    rx: mpsc::UnboundedReceiver<Result<u16>>,
    _cancel: Box<dyn Send>,
}

impl Stream for ForwardStream {
    type Item = Result<u16>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 隔一阵一份的：主机信息（[`Connection::system_watch`]、[`Connection::system_hosts`]）、SSH 主机的负载
/// （[`Connection::ssh_load`]）、监听在这台电脑上的转发（[`Connection::ssh_forward_open`]）。连不上以一个错误结束，
/// 量不了的以 [`Unsupported`] 结束，那边的 ssh 自己退出了就到头。丢弃就是停下。
pub struct Samples<T> {
    rx: mpsc::UnboundedReceiver<Result<serde_json::Value>>,
    _cancel: Box<dyn Send>,
    what: std::marker::PhantomData<fn() -> T>,
}

impl<T: serde::de::DeserializeOwned> Stream for Samples<T> {
    type Item = Result<T>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let read = |sample: Result<serde_json::Value>| Ok(serde_json::from_value(sample?)?);
        Pin::new(&mut self.rx)
            .poll_next(cx)
            .map(|sample| sample.map(read))
    }
}

/// 那台量不了占用（没有 `/proc`）：不用再问。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported;

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(fr_core::i18n::tr("无法读取此主机的占用"))
    }
}

impl std::error::Error for Unsupported {}

/// 一台电脑保存的仓库列表和工作区：先来现在的整份，之后每次有改动来一份新的
/// （见 [`Connection::state_watch`]）。连接断了，流以一个错误结束。丢弃就不订阅了。
pub struct StateStream {
    rx: mpsc::UnboundedReceiver<Result<fr_core::store::Store>>,
    _cancel: Box<dyn Send>,
}

impl Stream for StateStream {
    type Item = Result<fr_core::store::Store>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 一台主机上的定时任务：先来现在的整份，之后每次有改动来一份新的（见 [`Connection::task_watch`]）。
/// 连接断了，流以一个错误结束。丢弃就不订阅了。
pub struct TaskStream {
    rx: mpsc::UnboundedReceiver<Result<fr_core::tasks::TaskFile>>,
    _cancel: Box<dyn Send>,
}

impl Stream for TaskStream {
    type Item = Result<fr_core::tasks::TaskFile>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 一台电脑上的终端列表：先来现在的整份，之后有变化（开了、结束了、有输出变成没输出……）来一份
/// 新的，有终端正在输出时每隔几秒也来一份（见 [`Connection::term_watch`]）。连接断了，流以一个
/// 错误结束。丢弃就不订阅了。
pub struct TermListStream {
    rx: mpsc::UnboundedReceiver<Result<Vec<TermInfo>>>,
    _cancel: Box<dyn Send>,
}

impl Stream for TermListStream {
    type Item = Result<Vec<TermInfo>>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 一台主机上的归档（见 [`Connection::archive_watch`]）：先来现在的整份，之后有变化来一份
/// 新的。连接断了，流以一个错误结束。丢弃就不订阅了。
pub struct ArchiveStream {
    rx: mpsc::UnboundedReceiver<Result<Vec<fr_core::protocol::Archived>>>,
    _cancel: Box<dyn Send>,
}

impl Stream for ArchiveStream {
    type Item = Result<Vec<fr_core::protocol::Archived>>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 一个对话会话推来的（见 [`Connection::agent_watch`]）：第一块里是整份，之后是改动。会话
/// 结束了流就结束；连接断了，流以一个错误结束。丢弃就不订阅了。
pub struct AgentStream {
    rx: mpsc::UnboundedReceiver<Result<Vec<fr_core::agent::Event>>>,
    _cancel: Box<dyn Send>,
}

impl Stream for AgentStream {
    type Item = Result<Vec<fr_core::agent::Event>>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 要传到服务器上的东西从哪来。
pub enum UploadSource {
    /// 本机的一个文件，边读边传
    File(PathBuf),
    /// 已经打开的文件，边读边传（手机上选的文件：系统只给句柄，不给路径）
    Open(std::fs::File),
    /// 已经在内存里的（比如剪贴板里的图片）
    Bytes(Vec<u8>),
}

/// 上传、下载流里的一项。
pub enum UploadItem {
    /// 已经传了多少、一共多少（字节）
    Progress { sent: u64, total: u64 },
    /// 传完了：文件的完整路径（上传是服务器上的，下载是本机的）
    Done(String),
}

/// 一次上传或下载。丢弃就是不传了，已经传过去的那部分会删掉。出错时流以一个错误结束。
pub struct UploadStream {
    rx: mpsc::UnboundedReceiver<Result<UploadItem>>,
}

impl UploadStream {
    /// 在自己的线程里做（读写文件、等服务器回音都会卡住）；`work` 往给它的那一头报进度和结果。
    pub(crate) fn spawn(
        work: impl FnOnce(&mpsc::UnboundedSender<Result<UploadItem>>) -> Result<()> + Send + 'static,
    ) -> UploadStream {
        let (tx, rx) = mpsc::unbounded();
        let for_error = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("kuai-transfer".into())
            .spawn(move || {
                if let Err(err) = work(&tx) {
                    let _ = tx.unbounded_send(Err(err));
                }
            });
        if let Err(err) = spawned {
            let _ = for_error.unbounded_send(Err(err.into()));
        }
        UploadStream { rx }
    }
}

impl Stream for UploadStream {
    type Item = Result<UploadItem>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 替哪台主机问的（连主机、测试连接、转发端口途中）：弹窗里写明，不然分不清是哪台的密码。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptHost {
    pub name: String,
    /// 是途中的跳板机，不是要连的那台
    pub jump: bool,
}

/// 回答密码请求的函数：参数是提示文字、替哪台主机问的（不知道为 None）、「是不是答错了以后再问」；
/// 返回 None 表示用户取消。在后台线程里调用，可以一直等。
type PromptHandler = Arc<dyn Fn(&str, Option<&PromptHost>, bool) -> Option<String> + Send + Sync>;

static PROMPT_HANDLER: OnceLock<PromptHandler> = OnceLock::new();

/// 程序启动时调用一次：以后本机的 git、主机上的 git、本机的 kuaid 替连主机的 ssh 要密码或密钥口令
/// 时，都调用 `handler`。不调用的话，要密码的操作直接失败。
///
/// 本机这边把当前程序设成 askpass 程序，所以 `main` 的开头要先调用
/// `fr_core::askpass::run_helper`。
pub fn init_prompts(
    handler: impl Fn(&str, Option<&PromptHost>, bool) -> Option<String> + Send + Sync + 'static,
) -> Result<()> {
    let handler: PromptHandler = Arc::new(handler);
    if PROMPT_HANDLER.set(handler.clone()).is_err() {
        bail!(tr("init_prompts 只能调用一次"));
    }
    let exe = fr_core::exe::path()?;
    // Unix 上的套接字放运行目录（Windows 上听本机端口，用不到目录）
    #[cfg(unix)]
    let dir = local_run_dir();
    #[cfg(not(unix))]
    let dir = std::env::temp_dir();
    // 本机的 git 问的
    let env = fr_core::askpass::serve_tagged_in(&dir, &exe, move |prompt, _tag| {
        handler(prompt, None, false)
    })?;
    fr_core::git::set_extra_env(env);
    Ok(())
}

/// 只设回答提问的函数，不起本机的 askpass：手机上没有本机的 git、ssh，提问只来自主机上的 kuaid
/// （远程页的 ssh 要密码、确认主机密钥）。和 [`init_prompts`] 二选一，只能调用一次。
pub fn init_remote_prompts(
    handler: impl Fn(&str, Option<&PromptHost>, bool) -> Option<String> + Send + Sync + 'static,
) -> Result<()> {
    let handler: PromptHandler = Arc::new(handler);
    if PROMPT_HANDLER.set(handler).is_err() {
        bail!(tr("init_prompts 只能调用一次"));
    }
    Ok(())
}

pub(crate) fn prompt_handler() -> Option<PromptHandler> {
    PROMPT_HANDLER.get().cloned()
}

/// `prompt` 问的是不是登录要的密码或私钥口令，是哪一种。口令只认 ssh 自己解私钥时的那一句
/// （`Enter passphrase for key '…'`：主机在键盘交互认证里问的话，OpenSSH 8.5 起前面都带
/// 「(用户@主机)」，开头对不上）；用户名、主机密钥、验证码不是。
pub(crate) fn login_secret(prompt: &str) -> Option<PromptKind> {
    match fr_core::askpass::prompt_kind(prompt) {
        PromptKind::Password => Some(PromptKind::Password),
        PromptKind::Passphrase if prompt.trim_start().starts_with("Enter passphrase for key") => {
            Some(PromptKind::Passphrase)
        }
        _ => None,
    }
}

/// 仓库所在的地方：本机，或者某台服务器的连接。
#[derive(Clone)]
pub enum Channel {
    Local,
    Remote(Arc<Connection>),
}

/// `path` 穿过一个文件：在压缩包里面，磁盘上读不到，由主机上的插件列、读。`whole`：它自己是文件的也算
/// （列它里面的）。
fn through_file(repo: &str, path: &str, whole: bool) -> bool {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let count = parts.len().saturating_sub(usize::from(!whole));
    let mut full = PathBuf::from(repo);
    parts[..count].iter().any(|part| {
        full.push(part);
        full.is_file()
    })
}

impl Channel {
    /// 本机的直接读盘；磁盘上没有（`gone`）、又在压缩包里的（见 [`through_file`]）问本机的 kuaid。
    fn disk_or_kuaid<T: Send + 'static>(
        &self,
        (repo, path, whole): (&str, &str, bool),
        disk: impl FnOnce(&str, &str) -> Result<T> + Send + 'static,
        gone: fn(&T) -> bool,
        ask: impl FnOnce(&Connection, &str, &str) -> BoxFuture<'static, Result<T>> + Send + 'static,
    ) -> BoxFuture<'static, Result<T>> {
        let (repo, path) = (repo.to_string(), path.to_string());
        let (at, inside) = (repo.clone(), path.clone());
        let read = local::blocking(move || {
            let read = disk(&at, &inside);
            let lost = read.as_ref().map_or(true, gone);
            Ok(match lost && through_file(&at, &inside, whole) {
                true => None,
                false => Some(read),
            })
        });
        let conn = self.kuaid();
        async move {
            match read.await? {
                Some(read) => read,
                None => ask(&*conn.await?, &repo, &path).await,
            }
        }
        .boxed()
    }

    /// 在仓库里执行 git，收齐输出。
    pub fn git(&self, repo: &str, args: Vec<String>) -> BoxFuture<'static, Result<GitOutput>> {
        self.git_with_input(repo, args, None)
    }

    /// 同 [`Self::git`]，`stdin` 写进 git 的标准输入（补丁、提交信息等）。
    pub fn git_with_input(
        &self,
        repo: &str,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GitOutput>> {
        match self {
            Channel::Local => local::git(repo, args, stdin),
            Channel::Remote(conn) => conn.git(repo, args, stdin),
        }
    }

    /// 执行 git，输出边产生边送回来。
    pub fn git_stream(&self, repo: &str, args: Vec<String>) -> GitStream {
        match self {
            Channel::Local => local::git_stream(repo, args, false, None),
            Channel::Remote(conn) => conn.git_stream(repo, args, false, None),
        }
    }

    /// 同 [`Self::git_stream`]，标准错误也边产生边送回来（[`StreamItem::Progress`]），`stdin` 写进
    /// git 的标准输入。
    pub fn git_progress_with_input(
        &self,
        repo: &str,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> GitStream {
        match self {
            Channel::Local => local::git_stream(repo, args, true, stdin),
            Channel::Remote(conn) => conn.git_stream(repo, args, true, stdin),
        }
    }

    /// 监听仓库的变化。
    pub fn watch(&self, repo: &str) -> ChangeStream {
        match self {
            Channel::Local => local::watch(repo),
            Channel::Remote(conn) => conn.watch(repo),
        }
    }

    /// 列出目录下的子目录，标出哪些是仓库。
    pub fn list_dir(&self, path: &str) -> BoxFuture<'static, Result<DirListing>> {
        self.list_dir_with(path, false)
    }

    /// 同 [`Self::list_dir`]；`hidden` 时以 `.` 开头的目录也列。
    pub fn list_dir_with(
        &self,
        path: &str,
        hidden: bool,
    ) -> BoxFuture<'static, Result<DirListing>> {
        match self {
            Channel::Local => local::list_dir(path, hidden),
            Channel::Remote(conn) => conn.list_dir(path, hidden),
        }
    }

    /// 仓库里 `dir` 这一层的文件和目录（`dir` 相对仓库根，空字符串是仓库根；不含 `.git`）。
    /// 压缩包里面的也列得出来，前提是主机上有插件能打开它。
    pub fn fs_list(&self, repo: &str, dir: &str) -> BoxFuture<'static, Result<Vec<FsEntry>>> {
        match self {
            Channel::Local => self.disk_or_kuaid(
                (repo, dir, true),
                fr_core::files::list,
                |_| false,
                |conn, repo, dir| conn.fs_list(repo, dir, false),
            ),
            Channel::Remote(conn) => conn.fs_list(repo, dir, false),
        }
    }

    /// 同 [`Self::fs_list`]，但只认仓库里的：本机网页服务、Markdown 预览读的是仓库的内容，不能
    /// 借仓库里的符号链接读到仓库外、`.git` 里去（见 [`fr_core::files::confined`]）。
    pub fn fs_list_confined(
        &self,
        repo: &str,
        dir: &str,
    ) -> BoxFuture<'static, Result<Vec<FsEntry>>> {
        match self {
            Channel::Local => {
                let (repo, dir) = (repo.to_string(), dir.to_string());
                local::blocking(move || fr_core::files::list_confined(&repo, &dir))
            }
            Channel::Remote(conn) => conn.fs_list(repo, dir, true),
        }
    }

    /// 同 [`Self::fs_stat`]，但只认仓库里的（见 [`Self::fs_list_confined`]）。
    pub fn fs_stat_confined(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => self.disk_or_kuaid(
                (repo, path, false),
                fr_core::files::stat_confined,
                |stat| !stat.exists,
                |conn, repo, path| conn.fs_stat(repo, path, true),
            ),
            Channel::Remote(conn) => conn.fs_stat(repo, path, true),
        }
    }

    /// 同 [`Self::fs_read`]，但只读仓库里的普通文件（见 [`Self::fs_list_confined`]）。
    pub fn fs_read_confined(
        &self,
        repo: &str,
        path: &str,
        offset: u64,
        len: u64,
        whole: Option<u64>,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        self.read_some(repo, path, (offset, len), whole, true)
    }

    /// 同 [`Self::fs_open`]，但只读仓库里的普通文件（见 [`Self::fs_list_confined`]）。
    pub fn fs_open_confined(
        &self,
        repo: &str,
        path: &str,
        limit: u64,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        self.open_whole(repo, path, limit, true)
    }

    /// 跑 git 的那台电脑上 git 的版本号（握手时 kuaid 报过）；认不出是 None。本机仓库的读写也由本机
    /// 的 kuaid 执行，看它报的；还没连上它时才看这个进程找到的。
    pub fn git_version(&self) -> Option<(u32, u32, u32)> {
        match self {
            Channel::Local => remote::Connection::shared_local_ready()
                .and_then(|conn| fr_core::git::parse_version(&conn.hello.git))
                .or_else(fr_core::git::local_version),
            Channel::Remote(conn) => fr_core::git::parse_version(&conn.hello.git),
        }
    }

    /// 是哪台电脑（[`Hello::machine`]）：查它上面的插件带来了什么。本机的还没连上 kuaid 时是空的。
    pub fn machine(&self) -> String {
        match self {
            Channel::Local => remote::Connection::shared_local_ready()
                .map_or(String::new(), |conn| conn.hello.machine.clone()),
            Channel::Remote(conn) => conn.hello.machine.clone(),
        }
    }

    /// 仓库目录里面还有哪些仓库（相对仓库根的路径），见 [`fr_core::files::find_repos`]。
    pub fn fs_repos(&self, repo: &str) -> BoxFuture<'static, Result<SubRepos>> {
        match self {
            Channel::Local => {
                let repo = repo.to_string();
                local::blocking(move || fr_core::files::find_repos(&repo))
            }
            Channel::Remote(conn) => conn.fs_repos(repo),
        }
    }

    /// 仓库里的一个文件现在的情况；不在了不算出错，`exists` 为假。
    pub fn fs_stat(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => self.disk_or_kuaid(
                (repo, path, false),
                fr_core::files::stat,
                |stat| !stat.exists,
                |conn, repo, path| conn.fs_stat(repo, path, false),
            ),
            Channel::Remote(conn) => conn.fs_stat(repo, path, false),
        }
    }

    /// 这台电脑上有没有插件能预览这个文件（照扩展名）：有的话打开它时问 [`Self::fs_preview`]。本机的
    /// 还没连上 kuaid 时等它连上，连不上算没有。
    pub fn previewable(&self, path: &str) -> BoxFuture<'static, bool> {
        let (conn, path) = (self.kuaid(), path.to_string());
        async move {
            (conn.await).is_ok_and(|conn| fr_core::offers::previewable(&conn.hello.machine, &path))
        }
        .boxed()
    }

    /// 把一个不能直接显示的文件转成能画的（`fs.preview`，由主机上的插件转）；`confine` 见
    /// [`Self::fs_open_confined`]。没成是怎么回事看 [`fr_core::preview::Refusal::of`]。
    pub fn fs_preview(
        &self,
        repo: &str,
        path: &str,
        confine: bool,
    ) -> BoxFuture<'static, Result<fr_core::preview::Preview>> {
        self.fs_preview_as(repo, path, confine, &[])
    }

    /// [`Self::fs_preview`]，写明这一端另外画得了什么（[`fr_core::preview::Accept`]）：画得了网页、表格样式的
    /// 照原样给。旧的 kuaid 不认，照旧回 Markdown、只有字的表格，不用先看能力。
    pub fn fs_preview_as(
        &self,
        repo: &str,
        path: &str,
        confine: bool,
        accept: &[fr_core::preview::Accept],
    ) -> BoxFuture<'static, Result<fr_core::preview::Preview>> {
        let (conn, repo, path) = (self.kuaid(), repo.to_string(), path.to_string());
        let accept = accept.to_vec();
        async move { (conn.await?.fs_preview(&repo, &path, confine, &accept)).await }.boxed()
    }

    /// 图片转方向存回原处（`fs.rotate`，能力 [`CAP_FS_ROTATE`](fr_core::protocol::CAP_FS_ROTATE)），见
    /// [`FsRotate`]。看过以后被改了的不存，结果里 `conflict` 为真；哪些存得回见
    /// [`fr_core::rotate::savable`]。
    pub fn fs_rotate(&self, params: FsRotate) -> BoxFuture<'static, Result<FsWritten>> {
        let conn = self.kuaid();
        async move { conn.await?.fs_rotate(&params).await }.boxed()
    }

    /// 这台电脑上某种后缀的文件换由谁打开（`plugin.opener.set`）。
    pub fn set_opener(&self, opener: Opener) -> BoxFuture<'static, Result<()>> {
        let conn = self.kuaid();
        async move { conn.await?.set_opener(&opener).await }.boxed()
    }

    /// 一个文件的两版各转一次预览再比（`fs.preview.diff`）。
    pub fn fs_preview_diff(
        &self,
        ask: &fr_core::preview_diff::Ask,
    ) -> BoxFuture<'static, Result<fr_core::preview_diff::Compared>> {
        let (conn, ask) = (self.kuaid(), ask.clone());
        async move { conn.await?.fs_preview_diff(&ask).await }.boxed()
    }

    /// 读出整个文件。比 `limit` 大的不读：字节是空的，调用方看 [`FsStat::size`] 决定怎么办。
    pub fn fs_open(
        &self,
        repo: &str,
        path: &str,
        limit: u64,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        self.open_whole(repo, path, limit, false)
    }

    /// [`Self::fs_open`]；`confine` 见 [`Self::fs_open_confined`]。
    fn open_whole(
        &self,
        repo: &str,
        path: &str,
        limit: u64,
        confine: bool,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        let (channel, repo, path) = (self.clone(), repo.to_string(), path.to_string());
        async move {
            let first = limit.min(fr_core::files::READ_MAX);
            let (mut stat, mut bytes) = channel
                .read_some(&repo, &path, (0, first), Some(limit), confine)
                .await?;
            if stat.size > limit {
                return Ok((stat, bytes));
            }
            // 读的这段时间里文件可能变长：读到没有了为止，但不超过上限
            while (bytes.len() as u64) < stat.size && (bytes.len() as u64) < limit {
                let rest = limit - bytes.len() as u64;
                let (_, more) = channel
                    .read_some(&repo, &path, (bytes.len() as u64, rest), None, confine)
                    .await?;
                if more.is_empty() {
                    break;
                }
                bytes.extend_from_slice(&more);
                stat.sum = fr_core::files::sum_of(&bytes);
            }
            Ok((stat, bytes))
        }
        .boxed()
    }

    /// 从 `offset` 起读最多 `len` 字节（一次不超过 `fr_core::files::READ_MAX`）。给了 `whole`
    /// 而文件比它大时不读，字节是空的（见 [`fr_core::files::read`]）。
    pub fn fs_read(
        &self,
        repo: &str,
        path: &str,
        offset: u64,
        len: u64,
        whole: Option<u64>,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        self.read_some(repo, path, (offset, len), whole, false)
    }

    /// [`Self::fs_read`]；`confine` 见 [`Self::fs_read_confined`]。
    fn read_some(
        &self,
        repo: &str,
        path: &str,
        (offset, len): (u64, u64),
        whole: Option<u64>,
        confine: bool,
    ) -> BoxFuture<'static, Result<(FsStat, Vec<u8>)>> {
        match self {
            Channel::Local => {
                let read = match confine {
                    true => fr_core::files::read_confined,
                    false => fr_core::files::read,
                };
                self.disk_or_kuaid(
                    (repo, path, false),
                    move |repo, path| read(repo, path, offset, len, whole),
                    |_| false,
                    move |conn, repo, path| conn.fs_read(repo, path, (offset, len), whole, confine),
                )
            }
            Channel::Remote(conn) => conn.fs_read(repo, path, (offset, len), whole, confine),
        }
    }

    /// 写一个文件（整个换掉），见 [`FsWrite`]。磁盘上的和 `expect` 对不上时不写，结果里 `conflict` 为真。
    pub fn fs_write(
        &self,
        params: FsWrite,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<FsWritten>> {
        match self {
            Channel::Local => local::blocking(move || fr_core::files::write(&params, &bytes)),
            Channel::Remote(conn) => conn.fs_write(params, bytes),
        }
    }

    /// 建目录（路径上缺的一起建）；已经有了就失败。
    pub fn fs_mkdir(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<()>> {
        self.fs_mkdir_mode(repo, path, None)
    }

    /// 同 [`Self::fs_mkdir`]，按 `mode` 的权限位建（见 [`fr_core::files::make_dir_mode`]）。旧版
    /// kuaid 不认 `mode`，照它自己的 umask 建：先看 [`Self::creates_with_mode`]。
    pub fn fs_mkdir_mode(
        &self,
        repo: &str,
        path: &str,
        mode: Option<u32>,
    ) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::make_dir_mode(&repo, &path, mode))
            }
            Channel::Remote(conn) => {
                let mut params = json!({ "repo": repo, "path": path });
                if let Some(mode) = mode {
                    params["mode"] = json!(mode);
                }
                conn.fs_simple(m::FS_MKDIR, params)
            }
        }
    }

    /// 新建目录、文件时给的权限位主机上照着建（能力 `fs_mode`）。本机的一直照着建。
    pub fn creates_with_mode(&self) -> bool {
        match self {
            Channel::Local => true,
            Channel::Remote(conn) => conn.can(fr_core::protocol::CAP_FS_MODE),
        }
    }

    /// 图片转了方向能不能存回（能力 `fs_rotate`，见 [`Self::fs_rotate`]）。本机的也由 kuaid 转，版本总对得上。
    pub fn rotates(&self) -> bool {
        match self {
            Channel::Local => true,
            Channel::Remote(conn) => conn.can(fr_core::protocol::CAP_FS_ROTATE),
        }
    }

    /// 删除文件或目录（连里面的一起）。本机的移到回收站，服务器上的永久删除。
    pub fn fs_remove(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || local::trash(&repo, &path))
            }
            Channel::Remote(conn) => {
                conn.fs_simple(m::FS_REMOVE, json!({ "repo": repo, "path": path }))
            }
        }
    }

    /// 改名；`to` 已经有了就失败。
    pub fn fs_rename(&self, repo: &str, from: &str, to: &str) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, from, to) = (repo.to_string(), from.to_string(), to.to_string());
                local::blocking(move || fr_core::files::rename(&repo, &from, &to))
            }
            Channel::Remote(conn) => conn.fs_simple(
                m::FS_RENAME,
                json!({ "repo": repo, "path": from, "to": to }),
            ),
        }
    }

    /// 同 [`Channel::fs_list`]，`.git` 也列。把目录映射到本机时用（下面几个也是），见 `fr-mount`。
    pub fn fs_list_all(&self, repo: &str, dir: &str) -> BoxFuture<'static, Result<Vec<FsEntry>>> {
        match self {
            Channel::Local => {
                let (repo, dir) = (repo.to_string(), dir.to_string());
                local::blocking(move || fr_core::files::list_with(&repo, &dir, true))
            }
            Channel::Remote(conn) => conn.fs_list_all(repo, dir),
        }
    }

    /// 把 `bytes` 写到文件的 `offset` 那里，别的地方不动；`create` 为真时文件不在就新建。`id`
    /// 不是 0 时主机上这个路径已换成别的文件就不写（见 [`fr_core::files::write_at`]；旧版 kuaid
    /// 不认，照写）。
    ///
    /// 同一个文件的写入按调用的先后做：kuaid 那边排着队，本机的当场写完。
    pub fn fs_pwrite(
        &self,
        repo: &str,
        path: &str,
        offset: u64,
        bytes: Vec<u8>,
        create: bool,
        id: u64,
    ) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => futures::future::ready(fr_core::files::write_at(
                repo, path, offset, &bytes, create, id,
            ))
            .boxed(),
            Channel::Remote(conn) => {
                let mut params =
                    json!({ "repo": repo, "path": path, "offset": offset, "create": create });
                if id != 0 {
                    params["id"] = json!(id);
                }
                conn.fs_call(m::FS_PWRITE, params, bytes)
            }
        }
    }

    /// 把 `bytes` 接到文件末尾，按主机上这时候的末尾（见 [`fr_core::files::append`]）。`id`、
    /// 先后同 [`Self::fs_pwrite`]。
    pub fn fs_append(
        &self,
        repo: &str,
        path: &str,
        bytes: Vec<u8>,
        id: u64,
    ) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => {
                futures::future::ready(fr_core::files::append(repo, path, &bytes, id)).boxed()
            }
            Channel::Remote(conn) => {
                let mut params = json!({ "repo": repo, "path": path, "append": true });
                if id != 0 {
                    params["id"] = json!(id);
                }
                conn.fs_call(m::FS_PWRITE, params, bytes)
            }
        }
    }

    /// 改权限位（见 [`fr_core::files::set_mode`]）。
    pub fn fs_chmod(
        &self,
        repo: &str,
        path: &str,
        mode: u32,
    ) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::set_mode(&repo, &path, mode))
            }
            Channel::Remote(conn) => {
                let params = json!({ "repo": repo, "path": path, "mode": mode });
                conn.fs_call(m::FS_CHMOD, params, Vec::new())
            }
        }
    }

    /// 把已有的文件截短或接长到 `size`。`id` 同 [`Self::fs_pwrite`]。
    pub fn fs_resize(
        &self,
        repo: &str,
        path: &str,
        size: u64,
        id: u64,
    ) -> BoxFuture<'static, Result<FsStat>> {
        self.resize_with(repo, path, size, false, None, id)
    }

    /// 把文件截短或接长到 `size`。`new` 为真是新建一个文件（已经有了就失败），按 `mode` 的权限位
    /// 建（同 [`Self::fs_mkdir_mode`]）。
    pub fn fs_resize_mode(
        &self,
        repo: &str,
        path: &str,
        size: u64,
        new: bool,
        mode: Option<u32>,
    ) -> BoxFuture<'static, Result<FsStat>> {
        self.resize_with(repo, path, size, new, mode, 0)
    }

    fn resize_with(
        &self,
        repo: &str,
        path: &str,
        size: u64,
        new: bool,
        mode: Option<u32>,
        id: u64,
    ) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || {
                    fr_core::files::resize_mode(&repo, &path, size, new, mode, id)
                })
            }
            Channel::Remote(conn) => {
                let mut params = json!({ "repo": repo, "path": path, "size": size, "new": new });
                if let Some(mode) = mode {
                    params["mode"] = json!(mode);
                }
                if id != 0 {
                    params["id"] = json!(id);
                }
                conn.fs_call(m::FS_RESIZE, params, Vec::new())
            }
        }
    }

    /// 把文件刷到磁盘上（见 [`fr_core::files::sync`]）。
    pub fn fs_sync(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::sync(&repo, &path))
            }
            Channel::Remote(conn) => {
                let params = json!({ "repo": repo, "path": path });
                conn.fs_call(m::FS_SYNC, params, Vec::new())
            }
        }
    }

    /// 改文件的修改时间（1970 年起的毫秒数）。
    pub fn fs_touch(
        &self,
        repo: &str,
        path: &str,
        mtime: u64,
    ) -> BoxFuture<'static, Result<FsStat>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::set_mtime(&repo, &path, mtime))
            }
            Channel::Remote(conn) => {
                let params = json!({ "repo": repo, "path": path, "mtime": mtime });
                conn.fs_call(m::FS_TOUCH, params, Vec::new())
            }
        }
    }

    /// 目录所在的盘一共多大、还剩多少。
    pub fn fs_space(&self, repo: &str) -> BoxFuture<'static, Result<FsSpace>> {
        match self {
            Channel::Local => {
                let repo = repo.to_string();
                local::blocking(move || fr_core::files::space(&repo))
            }
            Channel::Remote(conn) => conn.fs_call(m::FS_SPACE, json!({ "repo": repo }), Vec::new()),
        }
    }

    /// 改名，`to` 已经有就盖掉（目录只能盖空目录；`keep`：权限照被盖掉的，见
    /// [`fr_core::files::rename_over`]）。
    pub fn fs_rename_over(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        keep: bool,
    ) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, from, to) = (repo.to_string(), from.to_string(), to.to_string());
                local::blocking(move || fr_core::files::rename_over(&repo, &from, &to, keep))
            }
            Channel::Remote(conn) => {
                let params = json!({
                    "repo": repo, "path": from, "to": to, "replace": true, "keep": keep,
                });
                conn.fs_simple(m::FS_RENAME, params)
            }
        }
    }

    /// 只删这一种（`dir` 为真是空目录，为假是文件），永久删除（见 [`fr_core::files::remove_kind`]）。
    pub fn fs_remove_kind(
        &self,
        repo: &str,
        path: &str,
        dir: bool,
    ) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::remove_kind(&repo, &path, dir))
            }
            Channel::Remote(conn) => {
                let kind = if dir { "dir" } else { "file" };
                let params = json!({ "repo": repo, "path": path, "kind": kind });
                conn.fs_simple(m::FS_REMOVE, params)
            }
        }
    }

    /// 只删文件和空目录，永久删除（本机的也不进回收站：这是映射出来的盘上的删除，系统自己管回收站）。
    pub fn fs_remove_shallow(&self, repo: &str, path: &str) -> BoxFuture<'static, Result<()>> {
        match self {
            Channel::Local => {
                let (repo, path) = (repo.to_string(), path.to_string());
                local::blocking(move || fr_core::files::remove_shallow(&repo, &path))
            }
            Channel::Remote(conn) => {
                let params = json!({ "repo": repo, "path": path, "shallow": true });
                conn.fs_simple(m::FS_REMOVE, params)
            }
        }
    }

    /// 把仓库里的一个文件存到本机的 `dest`（已经有就换掉）。传完给出 `dest`。
    pub fn fs_download(&self, repo: &str, path: &str, dest: PathBuf) -> UploadStream {
        match self {
            Channel::Local => {
                let source = fr_core::files::resolve_inside(repo, path);
                let (repo, path, conn) = (repo.to_string(), path.to_string(), self.kuaid());
                UploadStream::spawn(move |tx| {
                    if !through_file(&repo, &path, false) {
                        return local::copy(&source?, &dest, true, None, tx);
                    }
                    let conn = futures::executor::block_on(conn)?;
                    let mut down = conn.fs_download(&repo, &path, dest);
                    while let Some(item) = futures::executor::block_on(down.next()) {
                        // 没人等了（用户取消了）：不传了
                        if tx.unbounded_send(item).is_err() {
                            break;
                        }
                    }
                    Ok(())
                })
            }
            Channel::Remote(conn) => conn.fs_download(repo, path, dest),
        }
    }

    /// 把本机的 `source` 放到仓库里的 `path`（相对仓库根，含文件名）。那里已经有文件时，
    /// `overwrite` 为真就换掉，为假就失败。传完给出它的完整路径。
    pub fn fs_upload(
        &self,
        repo: &str,
        path: &str,
        source: PathBuf,
        overwrite: bool,
    ) -> UploadStream {
        match self {
            Channel::Local => {
                let dest = fr_core::files::resolve_inside(repo, path);
                UploadStream::spawn(move |tx| local::copy(&source, &dest?, overwrite, None, tx))
            }
            Channel::Remote(conn) => conn.fs_upload(repo, path, source, overwrite, None),
        }
    }

    /// 用本机的 `source` 换掉仓库里已有的 `path`：传完时它得还是 `expect` 那个样子（上传前看到、
    /// 用户确认过的），不然不换、报错（[`fr_core::protocol::FilePut::expect`]）。旧版 kuaid 不认，
    /// 照样换。
    pub fn fs_upload_over(
        &self,
        repo: &str,
        path: &str,
        source: PathBuf,
        expect: FsExpect,
    ) -> UploadStream {
        match self {
            Channel::Local => {
                let dest = fr_core::files::resolve_inside(repo, path);
                UploadStream::spawn(move |tx| local::copy(&source, &dest?, true, Some(expect), tx))
            }
            Channel::Remote(conn) => conn.fs_upload(repo, path, source, true, Some(expect)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 终端流积着的输出超过上限就不收了_积着的也不再取() {
        // 取走的不算积着的：一直有人取，来多少都收
        let backlog = Backlog::default();
        for _ in 0..3 {
            assert!(backlog.add(TERM_BACKLOG / 2));
            backlog.take(TERM_BACKLOG / 2);
        }
        // 没人取：积过上限就不收了，取走了也不再收
        assert!(backlog.add(TERM_BACKLOG / 2));
        assert!(backlog.add(TERM_BACKLOG / 2));
        assert!(!backlog.add(1));
        backlog.take(TERM_BACKLOG);
        assert!(!backlog.add(1));

        // 流：积着的一块块给，给了就不算积着的；落后以后积着的不再给，说一声落后了，然后结束
        let backlog = Arc::new(Backlog::default());
        let (tx, rx) = mpsc::unbounded();
        let mut stream = TermStream {
            rx,
            backlog: backlog.clone(),
            ended: false,
            _cancel: Box::new(()),
        };
        // 收的线程做的事（见 remote.rs 的 dispatch）：没过上限就放进去，过了放一个 Lagging 叫醒取的那一头
        let deliver = |len: usize| {
            let added = backlog.add(len);
            let item = match added {
                true => TermItem::Output(vec![b'x'; len]),
                false => TermItem::Lagging,
            };
            tx.unbounded_send(Ok(item)).unwrap();
            added
        };
        let next = |stream: &mut TermStream| futures::executor::block_on(stream.next());
        assert!(deliver(10) && deliver(20));
        assert!(
            matches!(next(&mut stream), Some(Ok(TermItem::Output(bytes))) if bytes.len() == 10)
        );
        assert_eq!(backlog.bytes.load(Ordering::Acquire), 20);
        assert!(!deliver(TERM_BACKLOG));
        assert!(matches!(next(&mut stream), Some(Ok(TermItem::Lagging))));
        assert!(next(&mut stream).is_none());
    }

    #[test]
    fn 登录要的密码和口令认得出_别的不算() {
        assert_eq!(login_secret("u@h's password: "), Some(PromptKind::Password));
        assert_eq!(login_secret("(u@h) Password: "), Some(PromptKind::Password));
        assert_eq!(
            login_secret("Enter passphrase for key '/home/u/.ssh/id_ed25519': "),
            Some(PromptKind::Passphrase)
        );
        // 服务器在键盘交互认证里问的口令、验证码、用户名、主机密钥：都不是
        for prompt in [
            "(u@h) Enter passphrase for key 'k': ",
            "(u@h) Verification passphrase: ",
            "Verification code: ",
            "Username for 'https://example.com': ",
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
        ] {
            assert_eq!(login_secret(prompt), None, "{prompt}");
        }
    }
}
