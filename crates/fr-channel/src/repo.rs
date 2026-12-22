//! 仓库（`repo.*`、订阅主题 `repo`）和慢操作（`operation.*`）：kuaid 读 git、解析好，这边拿到的是
//! 结构化的数据（[`fr_core::repo`]）。本机仓库经这个进程共用的那条本机 kuaid 连接
//! （[`Connection::shared_local`]），主机上的经它的连接。

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use anyhow::Result;
use fr_core::events::{Items, Subscribe, Topic};
use fr_core::operation::{OpAsk, Operation, RemoteAsk};
use fr_core::protocol::{ApiError, CAP_GIT, CAP_GIT_WRITE, ErrorCode, method as m};
use fr_core::repo::{
    BlameAsk, BlameResult, BlobAsk, BlobResult, ChangedFile, CommitAsk, CommitRow, CompareAsk,
    CompareResult, ConfigAsk, ConflictMergeAsk, ContainsAsk, DiffAsk, DiffResult, ExportAsk,
    FileRead, FileVersion, FilesAsk, FilesKind, FindAsk, FindResult, HooksAsk, Ident, IdentResult,
    Impact, ImpactAsk, InitAsk, LocateAsk, Located, LogAsk, LogPage, MergePreview, OpMessage,
    PatchCheck, PathAsk, Pending, PlanAsk, PreviewAsk, RebasePlan, ReflogAsk, ReflogEntry, RepoAsk,
    RevsAsk, Snapshot, Staged, StatusAsk, StatusItem, TreeAsk, VersionAsk,
};
use fr_core::show::Details;
use fr_core::write::{CloneAsk, Fingerprint, FingerprintAsk, WriteAsk};
use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use futures::{FutureExt as _, Stream, StreamExt as _};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::remote::{self, parsed};
use crate::{Channel, Connection};

/// 一个仓库的订阅（[`Channel::repo_watch`]）：先来整份，之后有变化来新的整份。读不了（仓库目录删了、
/// 换了，kuaid 太旧）流以一个错误结束；和 kuaid 的连接断了（常驻进程重启、升级，主机断线）直接结束，
/// 不带错误。都是过一会儿再订。丢弃就不订阅了。
pub struct RepoStream(BoxStream<'static, Result<Snapshot>>);

impl Stream for RepoStream {
    type Item = Result<Snapshot>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_next_unpin(cx)
    }
}

/// 等一个慢操作（[`Channel::operation_wait`]）：变了来一份，最后一份是做完的样子，之后结束。丢弃只是
/// 不等了，操作照常做完。
pub struct OperationStream(BoxStream<'static, Result<Operation>>);

impl Stream for OperationStream {
    type Item = Result<Operation>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_next_unpin(cx)
    }
}

/// 一条流式请求收到的：订阅推来的整份、操作的进度。丢弃时取消请求。
struct Feed<T> {
    rx: mpsc::UnboundedReceiver<Result<T>>,
    _cancel: Box<dyn Send>,
}

impl<T> Stream for Feed<T> {
    type Item = Result<T>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

impl Connection {
    /// 这台的 kuaid 做得了这个仓库请求（能力 `git`，写和写之前看的读要 `git_write`）；做不了说是
    /// 哪一版。
    fn require_git(&self, method: &str) -> Result<()> {
        let write = m::REPO_PREP.contains(&method)
            || fr_core::write::METHODS.contains(&method)
            || method == m::REPO_CLONE;
        if self.can(if write { CAP_GIT_WRITE } else { CAP_GIT }) {
            return Ok(());
        }
        anyhow::bail!(ApiError::new(
            ErrorCode::Unsupported,
            fr_core::tf!(
                "此主机的 kuaid {version} 不支持此功能，请更新",
                version = self.hello.version.as_str()
            )
        ))
    }

    /// 发一个仓库的请求（`payload` 随请求带的字节），等回音：（结果，载荷）。
    fn repo_call(
        &self,
        method: &str,
        params: Value,
        payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<(Value, Vec<u8>)>> {
        if let Err(err) = self.require_git(method) {
            return futures::future::ready(Err(err)).boxed();
        }
        self.call(method, params, payload)
    }

    /// 发一个流式请求，收到的交给 `pending`（拿着 `tx` 的另一头）。
    fn feed<T>(
        &self,
        method: &str,
        params: Value,
        payload: Vec<u8>,
        tx: mpsc::UnboundedSender<Result<T>>,
        rx: mpsc::UnboundedReceiver<Result<T>>,
        pending: remote::Pending,
    ) -> Feed<T> {
        if let Err(err) = self.require_git(method) {
            let _ = tx.unbounded_send(Err(err));
            return Feed {
                rx,
                _cancel: Box::new(()),
            };
        }
        let _cancel = self.open_stream(method, params, payload, pending, move |err| {
            let _ = tx.unbounded_send(Err(err));
        });
        Feed { rx, _cancel }
    }

    fn repo_feed(&self, repo: &str, summary: bool) -> Feed<Snapshot> {
        let params = Subscribe {
            topics: vec![Topic::Repo],
            repo: Some(repo.to_string()),
            summary,
            ..Default::default()
        };
        let params = serde_json::to_value(params).unwrap_or_default();
        let (tx, rx) = mpsc::unbounded();
        let pending = remote::Pending::Repo(tx.clone(), Items::default());
        self.feed(m::EVENTS_SUBSCRIBE, params, Vec::new(), tx, rx, pending)
    }

    fn operation_feed(&self, id: &str) -> Feed<Operation> {
        let params = serde_json::to_value(OpAsk { id: id.to_string() }).unwrap_or_default();
        self.write_feed(m::OPERATION_WAIT, params, Vec::new())
    }

    /// 回操作的流的请求：`operation.wait`、写。
    fn write_feed(&self, method: &str, params: Value, payload: Vec<u8>) -> Feed<Operation> {
        let (tx, rx) = mpsc::unbounded();
        let pending = remote::Pending::Operation(tx.clone());
        self.feed(method, params, payload, tx, rx, pending)
    }
}

impl Channel {
    /// 仓库的请求发给谁：主机上的是它的连接，本机的是共用的那条（连不上报错）。
    pub(crate) fn kuaid(&self) -> BoxFuture<'static, Result<Arc<Connection>>> {
        match self {
            Channel::Local => Connection::shared_local(),
            Channel::Remote(conn) => futures::future::ready(Ok(conn.clone())).boxed(),
        }
    }

    /// 发一个仓库的请求：（结果，载荷）。
    fn repo_call(
        &self,
        method: &'static str,
        params: &impl Serialize,
    ) -> BoxFuture<'static, Result<(Value, Vec<u8>)>> {
        self.repo_call_with(method, params, Vec::new())
    }

    /// 同 [`Self::repo_call`]，随请求带 `payload`。
    fn repo_call_with(
        &self,
        method: &'static str,
        params: &impl Serialize,
        payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<(Value, Vec<u8>)>> {
        let (params, conn) = (serde_json::to_value(params), self.kuaid());
        async move { conn.await?.repo_call(method, params?, payload).await }.boxed()
    }

    /// 同 [`Self::repo_call`]，结果读成 `T`。
    fn repo_get<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: &impl Serialize,
    ) -> BoxFuture<'static, Result<T>> {
        let call = self.repo_call(method, params);
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 同 [`Self::repo_call`]，结果是 `{items}`。
    fn repo_items<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: &impl Serialize,
    ) -> BoxFuture<'static, Result<Vec<T>>> {
        let call = self.repo_call(method, params);
        async move {
            let (mut result, _) = call.await?;
            parsed(result["items"].take())
        }
        .boxed()
    }

    /// 同 [`Self::repo_call`]，结果读成 `T`，载荷原样。
    fn repo_bytes<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: &impl Serialize,
    ) -> BoxFuture<'static, Result<(T, Vec<u8>)>> {
        let call = self.repo_call(method, params);
        async move {
            let (result, bytes) = call.await?;
            Ok((parsed(result)?, bytes))
        }
        .boxed()
    }

    /// 连上以后开一条流式请求；连不上，流以这个错误结束。`quiet` 时连接断了直接结束、不带错误。流里
    /// 拿着连接：本机那条别处都不用了也不断。
    fn open_feed<T: Send + 'static>(
        &self,
        quiet: bool,
        open: impl FnOnce(&Connection) -> Feed<T> + Send + 'static,
    ) -> BoxStream<'static, Result<T>> {
        let conn = self.kuaid();
        let mut open = Some(open);
        futures::stream::once(conn)
            .flat_map(move |conn| match (conn, open.take()) {
                (Ok(conn), Some(open)) => {
                    let feed = open(&conn);
                    // 断开时先标上断了、再给各处发错误，这里看得到
                    feed.filter(move |item| {
                        futures::future::ready(!(quiet && item.is_err() && !conn.is_alive()))
                    })
                    .boxed()
                }
                (Err(err), _) => futures::stream::once(async move { Err(err) }).boxed(),
                (Ok(_), None) => futures::stream::empty().boxed(),
            })
            .boxed()
    }

    /// 几个仓库的头部（分支、上游、领先落后、改动的计数、停在一半的操作）：订阅着的用现成的，别的
    /// 现读。读不了的那一项带 `error`，不影响别的。
    pub fn repo_status(&self, repos: Vec<String>) -> BoxFuture<'static, Result<Vec<StatusItem>>> {
        self.repo_items(m::REPO_STATUS, &StatusAsk { repos })
    }

    /// 订阅一个仓库（路径：工作树的根或其中的目录）。`summary` 只要头部（[`Snapshot::head`]），
    /// 别的是空的。
    pub fn repo_watch(&self, repo: &str, summary: bool) -> RepoStream {
        let repo = repo.to_string();
        RepoStream(self.open_feed(true, move |conn| conn.repo_feed(&repo, summary)))
    }

    /// 订阅着的仓库马上重读一遍（写完以后、按刷新时：`.git/config` 这类监听不到的改动也读得到）；
    /// 回话时新的已经推过来了。
    pub fn repo_refresh(&self, repo: &str) -> BoxFuture<'static, Result<()>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        let call = self.repo_call(m::REPO_REFRESH, &ask);
        async move { call.await.map(|_| ()) }.boxed()
    }

    /// 一页提交历史（见 [`LogAsk`]）。历史变了快照换新的；拿旧游标取，那份已经不在了回 `conflict`，
    /// 从头取。
    pub fn repo_log(&self, ask: &LogAsk) -> BoxFuture<'static, Result<LogPage>> {
        self.repo_get(m::REPO_LOG, ask)
    }

    /// 在提交历史里找（见 [`FindAsk`]）。
    pub fn repo_find(&self, ask: &FindAsk) -> BoxFuture<'static, Result<FindResult>> {
        self.repo_get(m::REPO_LOG_FIND, ask)
    }

    /// 当前分支和上游各多出的提交（待推送、待拉取）。没有上游都是空的。
    pub fn repo_pending(&self, repo: &str) -> BoxFuture<'static, Result<Pending>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        self.repo_get(m::REPO_PENDING, &ask)
    }

    /// 补丁（原样字节）和它的目录：各文件、各块在补丁里的位置（见 [`DiffAsk`]）。
    pub fn repo_diff(&self, ask: &DiffAsk) -> BoxFuture<'static, Result<(DiffResult, Vec<u8>)>> {
        self.repo_bytes(m::REPO_DIFF, ask)
    }

    /// 改了哪些文件、各增删几行（二进制的没有行数）。
    pub fn repo_diff_files(&self, ask: &DiffAsk) -> BoxFuture<'static, Result<Vec<ChangedFile>>> {
        self.repo_items(m::REPO_DIFF_FILES, ask)
    }

    /// 几个提交的详情，最多 500 个；有不存在的回 `not_found`。
    pub fn repo_commits(&self, ask: &CommitAsk) -> BoxFuture<'static, Result<Vec<Details>>> {
        self.repo_items(m::REPO_COMMIT_GET, ask)
    }

    /// 两边各多出几个提交、是哪些（见 [`CompareAsk`]）。
    pub fn repo_compare(&self, ask: &CompareAsk) -> BoxFuture<'static, Result<CompareResult>> {
        self.repo_get(m::REPO_COMPARE, ask)
    }

    /// 追溯：每一行出自哪个提交；各行的内容（原样字节，以换行隔开）在第二项里。
    pub fn repo_blame(&self, ask: &BlameAsk) -> BoxFuture<'static, Result<(BlameResult, Vec<u8>)>> {
        self.repo_bytes(m::REPO_BLAME, ask)
    }

    /// 一个提交里的全部文件。
    pub fn repo_tree(&self, ask: &TreeAsk) -> BoxFuture<'static, Result<Vec<String>>> {
        self.repo_items(m::REPO_TREE_LIST, ask)
    }

    /// 一个文件某个版本的内容（见 [`BlobAsk`]）。
    pub fn repo_blob(&self, ask: &BlobAsk) -> BoxFuture<'static, Result<(BlobResult, Vec<u8>)>> {
        self.repo_bytes(m::REPO_BLOB_GET, ask)
    }

    /// `path`（目录）所在仓库的根；不在仓库里是 None。目录进不去、仓库打不开的回错误。
    pub fn repo_locate(&self, path: &str) -> BoxFuture<'static, Result<Option<String>>> {
        let ask = LocateAsk {
            path: path.to_string(),
        };
        let call = self.repo_get::<Located>(m::REPO_LOCATE, &ask);
        async move { Ok(call.await?.root) }.boxed()
    }

    /// 仓库里的文件（`git ls-files`，见 [`FilesKind`]）。
    pub fn repo_files(
        &self,
        repo: &str,
        kind: FilesKind,
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = FilesAsk {
            repo: repo.to_string(),
            kind,
        };
        self.repo_items(m::REPO_FILES, &ask)
    }

    /// `ids` 里不在任何分支、远程分支、标签上的（记录、贮藏不算）；不存在的跳过。
    pub fn repo_unreachable(
        &self,
        repo: &str,
        ids: Vec<String>,
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = CommitAsk {
            repo: repo.to_string(),
            ids,
            skip_missing: true,
        };
        self.repo_items(m::REPO_COMMIT_UNREACHABLE, &ask)
    }

    /// HEAD 和各分支的记录，新的在前，最多 `limit` 条。
    pub fn repo_reflog(
        &self,
        repo: &str,
        limit: usize,
    ) -> BoxFuture<'static, Result<Vec<ReflogEntry>>> {
        let ask = ReflogAsk {
            repo: repo.to_string(),
            limit: Some(limit),
        };
        self.repo_items(m::REPO_REFLOG, &ask)
    }

    /// 没有任何引用、记录指向的提交（`git fsck`，大仓库要一会儿），新的在前。
    pub fn repo_dangling(&self, repo: &str) -> BoxFuture<'static, Result<Vec<CommitRow>>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        self.repo_items(m::REPO_DANGLING, &ask)
    }

    /// 一段提交有几个、前几个、几个推送过（见 [`ImpactAsk`]）。
    pub fn repo_impact(&self, ask: &ImpactAsk) -> BoxFuture<'static, Result<Impact>> {
        self.repo_get(m::REPO_IMPACT, ask)
    }

    /// 提交时会用的作者；没设置（git 猜不出邮箱）是 None。
    pub fn repo_ident(&self, repo: &str) -> BoxFuture<'static, Result<Option<Ident>>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        let call = self.repo_get::<IdentResult>(m::REPO_IDENT, &ask);
        async move { Ok(call.await?.author) }.boxed()
    }

    /// `names` 里装着（存在、能执行）的钩子。
    pub fn repo_hooks(
        &self,
        repo: &str,
        names: &[&str],
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = HooksAsk {
            repo: repo.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
        };
        self.repo_items(m::REPO_HOOKS, &ask)
    }

    /// git 给停在一半的合并、挑拣、还原准备的提交说明（注释行已去掉）；没有是 None。
    pub fn repo_op_message(&self, repo: &str) -> BoxFuture<'static, Result<Option<String>>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        let call = self.repo_get::<OpMessage>(m::REPO_OP_MESSAGE, &ask);
        async move { Ok(call.await?.message) }.boxed()
    }

    /// 含有 `commit` 的分支；`remote` 时是远程分支（`origin/main`，不含 `origin/HEAD`）。
    pub fn repo_branches_containing(
        &self,
        repo: &str,
        commit: &str,
        remote: bool,
    ) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = ContainsAsk {
            repo: repo.to_string(),
            commit: commit.to_string(),
            remote,
        };
        self.repo_items(m::REPO_BRANCH_CONTAINS, &ask)
    }

    /// 现在 HEAD 指着哪个提交、暂存了哪些文件（带暂存区里的对象号）。
    pub fn repo_staged(&self, repo: &str) -> BoxFuture<'static, Result<Staged>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        self.repo_get(m::REPO_STAGED, &ask)
    }

    /// 获取几个仓库：马上回操作，进度、结果用 [`Self::operation_wait`] 等。
    pub fn repo_fetch(&self, ask: &RemoteAsk) -> BoxFuture<'static, Result<Operation>> {
        self.repo_get(m::REPO_FETCH, ask)
    }

    /// 拉取几个仓库，只快进（分叉的不合并）。同 [`Self::repo_fetch`]。
    pub fn repo_pull(&self, ask: &RemoteAsk) -> BoxFuture<'static, Result<Operation>> {
        self.repo_get(m::REPO_PULL, ask)
    }

    /// 操作现在的样子；没有（过期了）回 `not_found`。
    pub fn operation_get(&self, id: &str) -> BoxFuture<'static, Result<Operation>> {
        self.repo_get(m::OPERATION_GET, &OpAsk { id: id.to_string() })
    }

    /// 取消操作：还没开始的不做，正在跑的结束它的进程。回现在的样子。
    pub fn operation_cancel(&self, id: &str) -> BoxFuture<'static, Result<Operation>> {
        self.repo_get(m::OPERATION_CANCEL, &OpAsk { id: id.to_string() })
    }

    /// 等操作做完（见 [`OperationStream`]）。
    pub fn operation_wait(&self, id: &str) -> OperationStream {
        let id = id.to_string();
        OperationStream(self.open_feed(false, move |conn| conn.operation_feed(&id)))
    }

    /// 几个文件现在内容的指纹（见 [`FingerprintAsk`]）：确认框打开时取，写的时候放进 `expect`。
    pub fn repo_fingerprint(&self, ask: &FingerprintAsk) -> BoxFuture<'static, Result<String>> {
        let call = self.repo_get::<Fingerprint>(m::REPO_FINGERPRINT, ask);
        async move { Ok(call.await?.token) }.boxed()
    }

    /// 整理提交前读的：起点到 HEAD 的提交（见 [`PlanAsk`]）。
    pub fn repo_rebase_plan(&self, ask: &PlanAsk) -> BoxFuture<'static, Result<RebasePlan>> {
        self.repo_get(m::REPO_REBASE_PLAN, ask)
    }

    /// 工作区里的一个文件，原样的字节和读之前算的散列（写回时交给 kuaid 核对）。
    pub fn repo_file_read(
        &self,
        repo: &str,
        path: &str,
    ) -> BoxFuture<'static, Result<(String, Vec<u8>)>> {
        let ask = PathAsk {
            repo: repo.to_string(),
            path: path.to_string(),
        };
        let call = self.repo_bytes::<FileRead>(m::REPO_FILE_READ, &ask);
        async move {
            let (read, bytes) = call.await?;
            Ok((read.hash, bytes))
        }
        .boxed()
    }

    /// 恢复文件前看目标版本（见 [`VersionAsk`]）。
    pub fn repo_file_version(&self, ask: &VersionAsk) -> BoxFuture<'static, Result<FileVersion>> {
        self.repo_get(m::REPO_FILE_VERSION, ask)
    }

    /// 冲突的文件按暂存区里的三份重新合并的结果（见 [`ConflictMergeAsk`]），不碰工作区。
    pub fn repo_conflict_merge(
        &self,
        ask: &ConflictMergeAsk,
    ) -> BoxFuture<'static, Result<Vec<u8>>> {
        let call = self.repo_call(m::REPO_CONFLICT_MERGE, ask);
        async move { Ok(call.await?.1) }.boxed()
    }

    /// 解决过冲突、还能恢复成冲突状态的文件。
    pub fn repo_conflict_resolved(&self, repo: &str) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        self.repo_items(m::REPO_CONFLICT_RESOLVED, &ask)
    }

    /// 补丁改了哪些文件、三种应用方式各自行不行。
    pub fn repo_patch_check(
        &self,
        repo: &str,
        patch: Vec<u8>,
    ) -> BoxFuture<'static, Result<PatchCheck>> {
        let ask = RepoAsk {
            repo: repo.to_string(),
        };
        let call = self.repo_call_with(m::REPO_PATCH_CHECK, &ask, patch);
        async move { parsed(call.await?.0) }.boxed()
    }

    /// 做成补丁（见 [`ExportAsk`]）。
    pub fn repo_patch_export(&self, ask: &ExportAsk) -> BoxFuture<'static, Result<Vec<u8>>> {
        let call = self.repo_call(m::REPO_PATCH_EXPORT, ask);
        async move { Ok(call.await?.1) }.boxed()
    }

    /// 把 `rev` 合进 HEAD 会冲突的文件，不冲突是空的；git 不到 2.38、读不出来是 None。
    pub fn repo_merge_preview(
        &self,
        repo: &str,
        rev: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<String>>>> {
        let ask = PreviewAsk {
            repo: repo.to_string(),
            rev: rev.to_string(),
        };
        let call = self.repo_get::<MergePreview>(m::REPO_MERGE_PREVIEW, &ask);
        async move { Ok(call.await?.conflicts) }.boxed()
    }

    /// 几个写法各指向哪个提交，不存在的是 None。
    pub fn repo_rev_parse(
        &self,
        repo: &str,
        revs: Vec<String>,
    ) -> BoxFuture<'static, Result<Vec<Option<String>>>> {
        let ask = RevsAsk {
            repo: repo.to_string(),
            revs,
        };
        self.repo_items(m::REPO_REV_PARSE, &ask)
    }

    /// 仓库配置里一个键的值，按配置里的先后；没配是空的。
    pub fn repo_config(&self, repo: &str, key: &str) -> BoxFuture<'static, Result<Vec<String>>> {
        let ask = ConfigAsk {
            repo: repo.to_string(),
            key: key.to_string(),
        };
        self.repo_items(m::REPO_CONFIG_GET, &ask)
    }

    /// 在已有的目录里建仓库，回仓库根（同 [`Self::repo_locate`]）。
    pub fn repo_init(&self, dir: &str) -> BoxFuture<'static, Result<Option<String>>> {
        let ask = InitAsk {
            dir: dir.to_string(),
        };
        let call = self.repo_get::<Located>(m::REPO_INIT, &ask);
        async move { Ok(call.await?.root) }.boxed()
    }

    /// 写（[`fr_core::write`]）：回操作的流，变了来一份，最后一份是做完的样子（同
    /// [`Self::operation_wait`]）。丢弃只是不等了，写照常做完。
    pub fn repo_write(&self, ask: &WriteAsk) -> OperationStream {
        let request = ask.request().map_err(anyhow::Error::from);
        let payload = ask.payload.clone();
        OperationStream(self.open_feed(false, move |conn| match request {
            Ok((method, params)) => conn.write_feed(method, params, payload),
            Err(err) => failed_feed(err),
        }))
    }

    /// 克隆（[`CloneAsk`]）：回操作的流，同 [`Self::repo_write`]。要停下用 [`Self::operation_cancel`]：
    /// kuaid 停下以后删掉没克隆完的目录。
    pub fn repo_clone(&self, ask: &CloneAsk) -> OperationStream {
        let params = serde_json::to_value(ask).map_err(anyhow::Error::from);
        OperationStream(self.open_feed(false, move |conn| match params {
            Ok(params) => conn.write_feed(m::REPO_CLONE, params, Vec::new()),
            Err(err) => failed_feed(err),
        }))
    }
}

/// 没发出去的流：只有这个错。
fn failed_feed(err: anyhow::Error) -> Feed<Operation> {
    let (tx, rx) = mpsc::unbounded();
    let _ = tx.unbounded_send(Err(err));
    Feed {
        rx,
        _cancel: Box::new(()),
    }
}
