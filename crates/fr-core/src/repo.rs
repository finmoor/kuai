//! 仓库接口（订阅主题 `repo`、`repo.*` 方法）的数据：kuaid 读 git、解析好，前端只管显示。
//!
//! 主题 `repo` 的对象（种类、编号：内容）：
//! - `head`、空：[`Head`]
//! - `file`、路径：[`Entry`]
//! - `branch`、`remote_branch`、短名：[`Branch`](crate::refs::Branch)；`tag`、名字：
//!   [`Tag`](crate::refs::Tag)
//! - `stash`、`stash@{n}`：[`Stash`](crate::refs::Stash)
//! - `worktree`、目录：[`Worktree`](crate::worktree::Worktree)
//! - `submodule`、路径：`{}`
//! - `remote`、名字：[`Remote`]

use serde::{Deserialize, Serialize};

use crate::state::InProgress;
use crate::status::{Entry, Kind};

/// 改动的文件最多推这么多个，再多只给计数（[`Head::files_truncated`]）。
pub const MAX_FILES: usize = 20_000;

/// 改动的文件按种类数。一个文件既有暂存的又有没暂存的，两边各算一次。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub staged: u32,
    /// 没暂存的改动，不含未跟踪、冲突
    pub unstaged: u32,
    pub untracked: u32,
    pub conflicted: u32,
}

impl Counts {
    pub fn of(entries: &[Entry]) -> Counts {
        let mut counts = Counts::default();
        for entry in entries {
            match entry.unstaged {
                Some(Kind::Untracked) => counts.untracked += 1,
                Some(Kind::Conflicted) => counts.conflicted += 1,
                Some(_) => counts.unstaged += 1,
                None => {}
            }
            if entry.staged.is_some() {
                counts.staged += 1;
            }
        }
        counts
    }
}

/// 一个仓库的头部：分支、上游、停在一半的操作、改动的计数。主题 `repo` 的 `head`，也是
/// `repo.status` 一项的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    /// 当前分支；分离的 HEAD 没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// HEAD 指向的提交；还没有提交的仓库没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    /// 停在一半的合并、变基、挑拣、还原
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<InProgress>,
    /// 变基停在哪（冲突、清单里的停下修改、拆分；停下修改时没有 `op`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebase: Option<crate::rebase::Paused>,
    #[serde(default)]
    pub counts: Counts,
    /// 改动的文件数，一个文件只算一次
    #[serde(default)]
    pub changes: u32,
    /// 改动的文件超过 [`MAX_FILES`]：`file` 只推了前面的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_truncated: bool,
    /// HEAD 那个提交
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Last>,
    /// 上次获取的时间（`FETCH_HEAD` 改的时间，Unix 秒）；没获取过没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<i64>,
    /// 提交历史的版本：分支、远程分支、标签、HEAD 变了就换（贮藏变了看 `stash`）。只用来比，
    /// 不同的常驻进程算的不一样
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub history: String,
}

/// 一个提交的时间（作者时间以外的提交时间，Unix 秒）和说明的第一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub time: i64,
    pub subject: String,
}

/// 一个远程。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    /// 获取用的地址；没配的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 推送用的地址（单独配了 `pushurl` 是它，不然同 `url`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_url: Option<String>,
    /// 默认分支（`refs/remotes/<远程>/HEAD` 指向的，不带远程名）；没记下的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// `repo.status {repos}` 的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusItem {
    /// 问的路径，原样
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Head>,
    /// 读不了：不是仓库、目录没了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `repo.log` 的视图：列哪些提交、怎么画。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LogView {
    /// 从这几个引用（完整的引用名、`HEAD`、哈希）往回列；不给是全部分支、远程分支、标签和 HEAD
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<Vec<String>>,
    /// 列全部时隐藏的引用（完整的名字）：只在它们上面的提交不列
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    /// 只走第一父提交。只在画图时裁，`parents` 照旧是全部
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_parent: bool,
    /// 贮藏画进去：紧挨在贮藏时的 HEAD 上面，新的在上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stashes: bool,
    /// 文件历史：从 HEAD（给了 `refs` 是它的第一个）往回改过这个文件的提交，跟着改名。连成一条线画
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 让 git 找的提交（按路径、改动内容、出现次数）。连成一条线画
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find: Option<LogFind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LogFind {
    pub by: crate::log::Find,
    pub text: String,
}

/// `repo.log {repo, view, cursor?, limit?}` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPage {
    /// 快照：同一个视图、同一份历史的各页一样；历史变了（`head.history`、贮藏）换新的
    pub snapshot: String,
    pub items: Vec<LogRow>,
    /// 接着取下一页；读完了没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// 到这一页为止最宽有几条泳道
    pub lanes: u16,
    /// 读完了才有：一共几行
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
}

/// 提交列表的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRow {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    /// 作者时间，Unix 秒
    pub time: i64,
    /// 指向它的引用，`%D` 的原样（`HEAD -> main, origin/main, tag: v1`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refs: String,
    /// 说明的第一行；贮藏是它的说明原文
    pub subject: String,
    /// 画进图里的贮藏
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stash: bool,
    pub graph: GraphRow,
}

/// 一行的图：节点在哪条泳道、什么颜色，要画的线段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphRow {
    pub lane: u16,
    pub color: u8,
    /// 有画不下的（在 [`crate::graph::MAX_LANES`] 条以外），界面在右边标一下
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clipped: bool,
    /// 线段 `[种类, 起点泳道, 终点泳道, 颜色]`；种类 0 从行顶直通行底，1 从行顶汇入节点，
    /// 2 从节点到行底
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segs: Vec<[u16; 4]>,
}

impl GraphRow {
    pub fn new(node: crate::graph::Node, segments: &[crate::graph::Segment]) -> GraphRow {
        use crate::graph::SegmentKind::*;
        GraphRow {
            lane: node.lane,
            color: node.color,
            clipped: node.clipped,
            segs: (segments.iter())
                .map(|s| {
                    let kind = match s.kind {
                        Through => 0,
                        ToNode => 1,
                        FromNode => 2,
                    };
                    [kind, s.from, s.to, s.color as u16]
                })
                .collect(),
        }
    }

    /// 还原成 [`crate::graph::Segment`]。
    pub fn segments(&self) -> impl Iterator<Item = crate::graph::Segment> + '_ {
        use crate::graph::SegmentKind::*;
        self.segs
            .iter()
            .map(|&[kind, from, to, color]| crate::graph::Segment {
                kind: match kind {
                    0 => Through,
                    1 => ToNode,
                    _ => FromNode,
                },
                from,
                to,
                color: color as u8,
            })
    }
}

/// diff 的一端（`repo.diff`、`repo.diff.files`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// 一个提交：哈希、完整的引用名、`HEAD`
    Commit(String),
    /// 暂存区
    Index,
    /// 工作区
    Worktree,
    /// 什么都没有：根提交的父、未跟踪的文件之前
    Empty,
}

/// `repo.diff {repo, from?, to, merge_base?, paths?, context?, ignore_ws?, max_bytes?}` 的结果；
/// 补丁的原样字节在载荷里，这里是目录（[`crate::diff::index`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffResult {
    pub files: Vec<crate::diff::File>,
    /// 补丁的散列：按块、按行暂存时带回来，核对还是这一份
    pub rev: String,
    /// 补丁超过 `max_bytes`，后面的文件没给（`omitted`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// `repo.diff.files` 的一项：改了的文件、增删的行数（二进制的没有）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: crate::diff::Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<u32>,
}

/// `repo.blame {repo, path, rev?}` 的结果。每一行的内容（原样字节，不含换行）在载荷里，用换行
/// 隔开。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlameResult {
    pub commits: Vec<crate::blame::BlameCommit>,
    /// 每一行 `[commits 的下标, 在那个提交里是第几行]`
    pub lines: Vec<[u32; 2]>,
}

/// `repo.blob.get {repo, rev?, path, stage?, filters?, max_bytes?}` 的结果，内容在载荷里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobResult {
    /// 原本多大（过了过滤器的不一定准：`cat-file -s` 量的是存着的那一份）
    pub size: u64,
    /// 超过 `max_bytes`，只给了前面的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// 不带提交图的一个提交（`repo.compare` 两边的）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRow {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    /// 作者时间，Unix 秒
    pub time: i64,
    /// 指向它的引用，`%D` 的原样
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refs: String,
    /// 说明的第一行
    pub subject: String,
}

/// `repo.compare {repo, base, other, limit?}` 的结果：两边各自独有的提交，新的在前，各最多 `limit` 个；
/// 个数是全部的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareResult {
    /// 对比有、基准没有的个数（领先）
    pub ahead: u32,
    /// 基准有、对比没有的个数（落后）
    pub behind: u32,
    pub ahead_commits: Vec<CommitRow>,
    pub behind_commits: Vec<CommitRow>,
    /// 两端的共同祖先（`git merge-base` 的第一个）：「从共同祖先比较」时旧的一端是它。没有共同
    /// 祖先、旧版 kuaid 不给时是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_base: Option<String>,
}

/// `repo.pending {repo}` 的结果：当前分支和上游各多出的提交。没有上游的都是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// 本地有、上游还没有的（待推送）
    pub ahead: Vec<String>,
    /// 上游有、本地还没有的（待拉取）
    pub behind: Vec<String>,
}

/// `repo.log.find` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindResult {
    /// 在哪个快照里找的（同 [`LogPage::snapshot`]）
    pub snapshot: String,
    /// 找到的那一行，从 0 数；没找到为 null
    #[serde(default)]
    pub row: Option<usize>,
    /// [`FindAsk::all`] 时：全部匹配的行，从小到大
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<usize>,
}

/// 主题 `repo` 还原成的整份（[`Snapshot::from_items`]）。只要头部的订阅只有 `head`，别的是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub head: Head,
    /// 分支、上游和改动的文件，同 `git status` 解析出来的
    pub status: crate::status::Status,
    pub refs: crate::refs::Refs,
    pub worktrees: Vec<crate::worktree::Worktree>,
    /// 子模块的路径
    pub submodules: Vec<String>,
    /// 远程，按 `git remote` 的顺序
    pub remotes: Vec<(String, Remote)>,
}

impl Snapshot {
    /// 从收到的对象还原。格式不对报错，调用方重新订阅。
    pub fn from_items(items: &crate::events::Items) -> anyhow::Result<Snapshot> {
        let head: Head = items.one("head")?.unwrap_or_default();
        let status = crate::status::Status {
            branch: head.branch.clone(),
            head: head.head.clone(),
            upstream: head.upstream.clone(),
            ahead: head.ahead,
            behind: head.behind,
            entries: items.list("file")?,
        };
        let refs = crate::refs::Refs {
            branches: items.list("branch")?,
            remotes: items.list("remote_branch")?,
            tags: items.list("tag")?,
            stashes: items.list("stash")?,
        };
        let submodules = items.entries::<serde_json::Value>("submodule")?;
        Ok(Snapshot {
            head,
            status,
            refs,
            worktrees: items.list("worktree")?,
            submodules: submodules.into_iter().map(|(path, _)| path).collect(),
            remotes: items.entries("remote")?,
        })
    }
}

/// `repo.status` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusAsk {
    pub repos: Vec<String>,
}

/// 只要仓库的参数（`repo.pending`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoAsk {
    pub repo: String,
}

/// `repo.log` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogAsk {
    pub repo: String,
    #[serde(default)]
    pub view: LogView,
    /// 上一页的 `next_cursor`；不给从头
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `repo.log.find` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindAsk {
    pub repo: String,
    #[serde(default)]
    pub view: LogView,
    /// 从这一行找起；不给从头
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    pub text: String,
    /// 只按提交号的开头找
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_id: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backward: bool,
    /// 读到头，在 [`FindResult::rows`] 里回全部匹配的行
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

/// 看改动时补丁最多取这么大（[`DiffAsk::max_bytes`]，不给是 16 MiB）。按块、按行写的时候 kuaid 照
/// 这个上限重读，看得到的改动就能按行操作。
pub const PATCH_VIEW_MAX: u64 = 256 << 20;

/// `repo.diff`、`repo.diff.files` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffAsk {
    pub repo: String,
    /// 不给：`to` 是提交时是它的第一个父提交（根提交是空的）；是暂存区时是 HEAD；是工作区时是
    /// 暂存区
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<End>,
    pub to: End,
    /// 两端都是提交时，从共同祖先比到 `to`（`from...to`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge_base: bool,
    /// 只比这几个路径；改名的把原路径也带上才看得到改名前后。未跟踪的文件（`from` 是空的、`to`
    /// 是工作区）只能给一个
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// 上下文行数，默认 3
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    /// 不算空白的差别：这样的补丁只能看，不能拿去按行暂存
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_ws: bool,
    /// 载荷最多多大，默认 16 MiB
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// 提交和工作区比时，按磁盘上的文件比：提交里有、取消了跟踪但还在磁盘上的（`git rm --cached`）
    /// 也算改了，不算删了。要给 `paths`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk: bool,
}

impl DiffAsk {
    /// 比到 `to`，别的照默认。
    pub fn new(repo: impl Into<String>, to: End) -> Self {
        Self {
            repo: repo.into(),
            from: None,
            to,
            merge_base: false,
            paths: Vec::new(),
            context: None,
            ignore_ws: false,
            max_bytes: None,
            disk: false,
        }
    }
}

/// `repo.compare` 的参数：两端是提交的写法。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareAsk {
    pub repo: String,
    pub base: String,
    pub other: String,
    /// 每边最多列几个，默认 300、最多 5000
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `repo.commit.get` 的参数：最多 500 个。`repo.commit.unreachable`（给的提交里哪些不在任何分支、
/// 远程分支、标签上，结果 `{items}`）也用它，不存在的跳过。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitAsk {
    pub repo: String,
    pub ids: Vec<String>,
    /// 不存在的跳过，不报 `not_found`：结果里只有找得到的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_missing: bool,
}

/// `repo.blame` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlameAsk {
    pub repo: String,
    pub path: String,
    /// 追溯这个提交里的版本；不给是工作区的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
}

/// `repo.tree.list` 的参数：这个提交里的全部文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeAsk {
    pub repo: String,
    pub rev: String,
}

/// `repo.blob.get` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobAsk {
    pub repo: String,
    pub path: String,
    /// 这个提交里的版本；不给是暂存区的（`stage`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    /// 暂存区的第几份：0 平常的，冲突时 1 共同祖先、2 自己的、3 对方的
    #[serde(default)]
    pub stage: u8,
    /// 过一遍过滤器（换行、LFS 这些），和检出到工作区的一样
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filters: bool,
    /// 最多多大，默认 64 MiB；超过的只给前面的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// `repo.reflog`：HEAD 和各分支的记录（`git log -g`），新的在前。结果 `{items}`（[`ReflogEntry`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReflogAsk {
    pub repo: String,
    /// 最多几条，默认 2000
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// 记录里的一条：HEAD 或一个分支移到了哪个提交。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReflogEntry {
    /// `HEAD` 或分支名
    pub reference: String,
    /// 记下的时间，Unix 秒
    pub time: i64,
    /// 移到的提交
    pub id: String,
    /// 记录里写的做了什么（`commit: …`、`checkout: moving from a to b`）
    pub action: String,
    /// 那个提交的说明的第一行
    pub subject: String,
}

/// 读记录的参数（[`parse_reflog`] 解析）。
pub fn reflog_args(limit: usize) -> Vec<String> {
    let max = format!("--max-count={limit}");
    [
        "log",
        "-g",
        "--no-color",
        "--date=unix",
        &max,
        "--format=%H%x00%gD%x00%gs%x00%s",
        "HEAD",
        "--branches",
        "--",
    ]
    .map(String::from)
    .to_vec()
}

/// 解析 [`reflog_args`] 的输出。`--date=unix` 时 `%gD` 是 `HEAD@{时间}`。
pub fn parse_reflog(out: &[u8]) -> Vec<ReflogEntry> {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\0');
            let id = parts.next()?.trim();
            let (reference, time) = parts.next()?.rsplit_once("@{")?;
            let time = time.strip_suffix('}')?.parse::<i64>().ok()?;
            let reference = reference.strip_prefix("refs/heads/").unwrap_or(reference);
            (id.len() >= 7).then(|| ReflogEntry {
                reference: reference.to_string(),
                time,
                id: id.to_string(),
                action: parts.next().unwrap_or_default().to_string(),
                subject: parts.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// `repo.impact`：一段提交（`rev-list` 的写法，如 `["main", "^HEAD"]`、`["a..b"]`；不能带 `--not`）
/// 有几个、前几个是什么、几个推送过。改写历史、丢提交之前的确认框用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactAsk {
    pub repo: String,
    pub range: Vec<String>,
    /// 也看哪些在远程分支上（推送过）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pushed: bool,
    /// 只顺着第一个父提交走（`--first-parent`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_parent: bool,
    /// 只算没推送过的（不在任何远程分支上）：`total` 是它们的个数
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpushed: bool,
    /// 只算不在别的分支、远程分支、标签里的：`range` 里写了全名的分支（`refs/heads/…`）不算「别的」
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
    /// 列前几个，默认 5，最多 100
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `repo.impact` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Impact {
    pub total: usize,
    /// 推送过的个数；没问，或者没推送的上千个、数不清时没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed: Option<usize>,
    /// 前几个，新的在前
    pub commits: Vec<ImpactCommit>,
}

/// [`Impact`] 列出的一个提交。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactCommit {
    #[serde(flatten)]
    pub commit: CommitRow,
    /// 在某个远程分支上（[`Impact::pushed`] 有值时才算数）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pushed: bool,
}

/// `repo.files` 列哪些文件（`git ls-files`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesKind {
    /// 跟踪着的（暂存区里的）
    #[default]
    Tracked,
    /// 跟踪着的，加上没被忽略的未跟踪文件；未跟踪的仓库列成目录
    All,
    /// 被忽略的；整个被忽略的目录列成一项
    Ignored,
}

/// `repo.files` 的参数。结果 `{items}`：相对仓库根、用 `/` 分隔的路径，按字节排，目录末尾带 `/`。不是
/// 仓库的目录也列得出 [`FilesKind::All`]（见 `files::walk_files`），别的报错。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesAsk {
    pub repo: String,
    #[serde(default)]
    pub kind: FilesKind,
}

/// 列文件的参数（`-z`：NUL 隔开）。
pub fn files_args(kind: FilesKind) -> Vec<String> {
    let flags: &[&str] = match kind {
        FilesKind::Tracked => &[],
        FilesKind::All => &["--cached", "--others", "--exclude-standard"],
        FilesKind::Ignored => &["--others", "--ignored", "--exclude-standard", "--directory"],
    };
    (["ls-files", "-z"].iter().chain(flags))
        .map(|arg| arg.to_string())
        .collect()
}

/// `repo.locate` 的参数：一个目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocateAsk {
    pub path: String,
}

/// `repo.locate` 的结果：所在仓库的根（git 算的，路径里的符号链接已解开）；不在仓库里没有。目录进不去、
/// 仓库打不开（不归自己、`safe.directory` 没放行）的回错误。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Located {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// 是别的仓库的工作树（`git worktree add` 建的）：点到它里面的文件时不登记进仓库列表
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
}

/// 提交时用的作者。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ident {
    pub name: String,
    pub email: String,
}

/// `repo.ident` 的结果：提交时会用的作者（`git var GIT_AUTHOR_IDENT`：仓库、全局配置、环境变量，和
/// 提交时同一套规则）；没设置（git 猜不出邮箱）时没有。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Ident>,
}

/// 读作者的参数（[`parse_ident`] 解析）。
pub fn ident_args() -> Vec<String> {
    ["var", "GIT_AUTHOR_IDENT"].map(String::from).to_vec()
}

/// 解析 [`ident_args`] 的输出：`名字 <邮箱> 时间 时区`。邮箱是空的算没设置。
pub fn parse_ident(text: &str) -> Option<Ident> {
    let open = text.find('<')?;
    let close = open + text[open..].find('>')?;
    let email = text[open + 1..close].trim().to_string();
    (!email.is_empty()).then(|| Ident {
        name: text[..open].trim().to_string(),
        email,
    })
}

/// `repo.hooks` 的参数：问哪几个钩子（`pre-commit` 这样的名字）。结果 `{items}`：其中装着的（存在、
/// 能执行），钩子目录按 `core.hooksPath`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksAsk {
    pub repo: String,
    pub names: Vec<String>,
}

/// `repo.op.message` 的结果：git 给停在一半的合并、挑拣、还原准备的提交说明（`MERGE_MSG`，去掉末尾列冲突文件的那段）；
/// 没有时没有。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// 去掉 git 在停下时的提交说明末尾加的那段：`# Conflicts:` 和下面一行一个的文件，前面的剪刀线；前后的空白
/// 也去掉。别的 `#` 开头的行是说明本来就有的（小标题、`#12 …`），留着。注释符照那一行写的认（可以用
/// `core.commentChar` 换）。
pub fn strip_conflicts(text: &str) -> String {
    let mut lines: Vec<&str> = text.trim_end().lines().collect();
    let found = (lines.iter().enumerate().rev()).find_map(|(at, line)| {
        let mark = line.strip_suffix(" Conflicts:")?;
        let listed =
            |line: &&str| (line.strip_prefix(mark)).is_some_and(|rest| rest.starts_with('\t'));
        (!mark.is_empty() && lines[at + 1..].iter().all(listed)).then_some((at, mark))
    });
    if let Some((at, mark)) = found {
        let block = lines[..at]
            .iter()
            .rev()
            .take_while(|line| line.starts_with(mark));
        let above = block.count();
        let cut = (at - above..at).find(|at| is_scissors(lines[*at]));
        lines.truncate(cut.unwrap_or(at));
    }
    // 合并签名的标签时，git 把核对签名的结果也写成注释
    lines.retain(|line| !line.starts_with("# gpg: "));
    lines.join("\n").trim().to_string()
}

/// 剪刀线：`commit.cleanup=scissors` 时 git 只去掉它下面的。
pub fn is_scissors(line: &str) -> bool {
    line.contains("------------------------ >8 ------------------------")
}

/// `repo.branch.contains` 的参数：哪些分支含有这个提交。结果 `{items}`：分支名，远程的写成
/// `origin/main`（不含 `origin/HEAD`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainsAsk {
    pub repo: String,
    pub commit: String,
    /// 看远程分支（不给是本地分支）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
}

/// 列含有 `commit` 的分支的参数（每行一个名字）。远程的用 `lstrip=2`：`refname:short` 把
/// `origin/HEAD` 写成「origin」，认不出来。
pub fn contains_args(commit: &str, remote: bool) -> Vec<String> {
    let (kind, format) = match remote {
        true => ("-r", "--format=%(refname:lstrip=2)"),
        false => ("--list", "--format=%(refname:lstrip=2)"),
    };
    ["branch", kind, "--contains", commit, format]
        .map(String::from)
        .to_vec()
}

/// 解析 [`contains_args`] 的输出。
pub fn parse_contains(out: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(out)
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.ends_with("/HEAD"))
        .map(str::to_string)
        .collect()
}

/// `repo.staged` 的结果：现在 HEAD 指着哪个提交、暂存区里相对它改了什么（只有暂存了的文件，带暂存区
/// 里的对象号）。提交前核对和审过的是不是同一份用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Staged {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub items: Vec<Entry>,
}

/// `repo.rebase.plan`：整理提交之前读的，起点到 HEAD 的提交。没给 `base` 是和上游的共同祖先。起点
/// 不在当前分支的历史上、找不到共同祖先时回 `bad_request`（话里说怎么办）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAsk {
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// `repo.rebase.plan` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebasePlan {
    /// 起点（提交号）和它说明的第一行
    pub base: String,
    pub base_subject: String,
    /// 起点之后到 HEAD 的提交，新的在前
    pub commits: Vec<crate::rebase::Candidate>,
    /// 其中没推送过的（不在远程分支上）；读不出来时没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<Vec<String>>,
    /// 每个提交改了几个文件
    pub counts: std::collections::HashMap<String, usize>,
}

/// 仓库和其中的一个路径（`repo.file.read`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathAsk {
    pub repo: String,
    pub path: String,
}

/// `repo.file.read`：工作区里的一个文件，原样的字节在载荷里。`hash` 是读之前算的散列
/// （`hash-object --no-filters`），写回时交给 `repo.conflict.save` 核对。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRead {
    pub hash: String,
}

/// `repo.conflict.merge`：冲突的文件按暂存区里的三份重新合并（`git merge-file`），结果在载荷里，
/// 不碰工作区。`style` 是 `merge`、`diff3` 或 `zdiff3`；`labels` 是当前、共同祖先、传入三边标记上
/// 写的名字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictMergeAsk {
    pub repo: String,
    pub path: String,
    pub style: String,
    pub labels: [String; 3],
}

/// `repo.patch.check`：补丁（请求的载荷）改了哪些文件，三种应用方式各自行不行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchCheck {
    /// 补丁里的文件；认不出补丁时没有，`error` 是 git 的原话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<crate::patchfile::PatchFile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 直接应用、应用并暂存、三方合并的预检：（路径，结果）；没跑出结果的是空的
    pub plain: Vec<(String, crate::patchfile::Fit)>,
    pub indexed: Vec<(String, crate::patchfile::Fit)>,
    pub three: Vec<(String, crate::patchfile::Fit)>,
}

/// `repo.patch.export`：做成能拿去别处应用的补丁（二进制文件带内容，不受 `diff.noprefix`、textconv
/// 影响），在载荷里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportAsk {
    pub repo: String,
    pub source: PatchSource,
}

/// 补丁从哪来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PatchSource {
    /// 未暂存的改动，`paths` 空着是全部；`untracked` 是要带上的未跟踪文件（各成一个新文件，最多
    /// 1000 个）
    Unstaged {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        untracked: Vec<String>,
    },
    /// 已暂存的改动，`paths` 空着是全部
    Staged {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
    /// 几个提交（带作者、时间、说明）：给新的在前，出来的旧的在前
    Commits { ids: Vec<String> },
    /// 一条贮藏里的改动，连同它收起来的未跟踪文件
    Stash { id: String },
    /// 两端之间（同 `repo.diff` 的写法）
    Range {
        from: End,
        to: End,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        merge_base: bool,
    },
}

/// `repo.file.version`：恢复文件之前看目标版本。`before` 时目标是 `commit` 的父提交。浅克隆里取不到
/// 父提交时回 `bad_request`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionAsk {
    pub repo: String,
    pub path: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
}

/// `repo.file.version` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    /// 目标提交；`before` 而 `commit` 没有父提交时没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// 目标提交里有这个文件
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exists: bool,
    /// 目标里没有、是在 `commit` 里从别的路径改名来的：改名前的路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    /// `commit` 说明的第一行
    pub subject: String,
}

/// `repo.merge.preview`：HEAD 和 `rev` 合并会不会冲突（`git merge-tree --write-tree`，不碰工作区）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewAsk {
    pub repo: String,
    pub rev: String,
}

/// `repo.merge.preview` 的结果：会冲突的文件，不冲突是空的；git 不到 2.38、读不出来时没有。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePreview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicts: Option<Vec<String>>,
}

/// `repo.rev.parse`：几个写法各指向哪个提交，回 `{items}`，不存在的是 null。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevsAsk {
    pub repo: String,
    pub revs: Vec<String>,
}

/// `repo.config.get`：仓库配置里一个键的值（`git config --get-all`，按配置里的先后），没配是空的。
/// 结果 `{items}`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigAsk {
    pub repo: String,
    pub key: String,
}

/// `repo.init`：在已有的目录里建仓库，回仓库根（同 `repo.locate`，[`Located`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitAsk {
    pub dir: String,
}

/// 读子模块的参数：`.gitmodules` 里的 `submodule.<名字>.path`。没有 `.gitmodules` 时失败，就是没有。
pub fn submodule_args() -> Vec<String> {
    [
        "config",
        "--file",
        ".gitmodules",
        "--get-regexp",
        r"^submodule\..*\.path$",
    ]
    .map(String::from)
    .to_vec()
}

/// 解析 [`submodule_args`] 的输出：每行是 `submodule.<名字>.path <路径>`。
pub fn parse_submodules(out: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|line| {
            line.split_once(' ')
                .map(|(_, path)| path.trim().to_string())
        })
        .filter(|path| !path.is_empty())
        .collect()
}

/// 读远程名字的参数（`git remote`）：没配地址的也列。
pub fn remote_args() -> Vec<String> {
    vec!["remote".into()]
}

/// 读远程地址的参数（`git remote -v`）。一个远程都没配时以 1 退出，按空的算。
pub fn remote_urls_args() -> Vec<String> {
    ["remote", "-v"].map(String::from).to_vec()
}

/// 解析 [`remote_urls_args`] 的输出：（名字，地址），`push` 时是推送用的。
pub fn parse_remote_urls(out: &[u8], push: bool) -> Vec<(String, String)> {
    let kind = if push { "(push)" } else { "(fetch)" };
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once('\t')?;
            let url = rest.trim().strip_suffix(kind)?.trim();
            (!name.is_empty() && !url.is_empty()).then(|| (name.to_string(), url.to_string()))
        })
        .collect()
}

/// 解析 [`remote_args`] 和 [`remote_urls_args`] 的输出：按 `git remote` 的顺序。
pub fn parse_remotes(names: &[u8], urls: &[u8]) -> Vec<(String, Remote)> {
    let (fetch, push) = (
        parse_remote_urls(urls, false),
        parse_remote_urls(urls, true),
    );
    let find = |list: &[(String, String)], name: &str| {
        (list.iter())
            .find(|(n, _)| n == name)
            .map(|(_, url)| url.clone())
    };
    String::from_utf8_lossy(names)
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let remote = Remote {
                url: find(&fetch, name),
                push_url: find(&push, name),
                head: None,
            };
            (name.to_string(), remote)
        })
        .collect()
}

/// 读 HEAD 那个提交的参数：提交时间、说明的第一行。还没有提交时失败。
pub fn last_args() -> Vec<String> {
    ["log", "-1", "--format=%ct%x09%s"]
        .map(String::from)
        .to_vec()
}

/// 解析 [`last_args`] 的输出。
pub fn parse_last(out: &[u8]) -> Option<Last> {
    let text = String::from_utf8_lossy(out);
    let (time, subject) = text.trim_end_matches(['\r', '\n']).split_once('\t')?;
    Some(Last {
        time: time.trim().parse().ok()?,
        subject: subject.to_string(),
    })
}

/// 提交历史的版本（[`Head::history`]）：引用的原样输出加上 HEAD 的散列。
pub fn history_key(refs_out: &[u8], head: &str) -> String {
    digest([refs_out, &[0], head.as_bytes()])
}

/// 几段字节连起来的散列（FNV-1a，64 位），十六进制。只用来比是不是同一份，不防伪造。
pub fn digest<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &byte in part {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod read_tests {
    use super::*;

    #[test]
    fn 读记录_时间在选择符里_短哈希不算() {
        let out = concat!(
            "c3\0HEAD@{300}\0reset: moving to c1\0step 1\n",
            "c2c2c2c\0refs/heads/feature@{200}\0commit: step 2\0step 2\n",
            "c1c1c1c\0HEAD@{100}\0checkout: moving from main to feature\0step 1\n",
        );
        let entries = parse_reflog(out.as_bytes());
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            ReflogEntry {
                reference: "feature".into(),
                time: 200,
                id: "c2c2c2c".into(),
                action: "commit: step 2".into(),
                subject: "step 2".into(),
            }
        );
        assert_eq!(entries[1].reference, "HEAD");
    }

    #[test]
    fn 作者_远程分支_说明里的注释() {
        let ident = parse_ident("Mia Wu <mia@example.com> 1700000000 +0800");
        assert_eq!(
            ident,
            Some(Ident {
                name: "Mia Wu".into(),
                email: "mia@example.com".into()
            })
        );
        assert_eq!(parse_ident("Mia <> 1700000000 +0800"), None);
        // `origin/HEAD` 只是指向默认分支的别名，不算
        assert_eq!(
            parse_contains(b"origin/HEAD\norigin/main\nupstream/dev\n"),
            ["origin/main", "upstream/dev"]
        );
        let strip = strip_conflicts;
        let plain = "Merge branch 'x'\n\n# Conflicts:\n#\ta.txt\n#\tb c.txt\n";
        assert_eq!(strip(plain), "Merge branch 'x'");
        // 说明本来就有的 `#` 行留着；注释符换过的照样认
        let own = "#12 做\n\n## 小节\n# 一\n\n; Conflicts:\n;\ta.txt\n";
        assert_eq!(strip(own), "#12 做\n\n## 小节\n# 一");
        let line = "------------------------ >8 ------------------------";
        let cut = format!("做\n\n# 二\n# {line}\n# 下面的都不要\n#\n# Conflicts:\n#\ta.txt\n");
        assert_eq!(strip(&cut), "做\n\n# 二");
        // 说明里自己写的，后面不是文件的
        let said = "做\n\n# Conflicts:\n- 和 a 撞了";
        assert_eq!(strip(said), said);
        assert_eq!(
            strip("Merge tag 'v1'\n\n# gpg: Good signature\n"),
            "Merge tag 'v1'"
        );
        assert_eq!(files_args(FilesKind::Tracked), ["ls-files", "-z"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 远程按名字的顺序_没配地址的也在() {
        let names = b"origin\nupstream\nbare\n";
        let urls = b"origin\thttps://a/x.git (fetch)\norigin\thttps://a/x.git (push)\nupstream\tgit@b:y.git (fetch)\n";
        let remotes = parse_remotes(names, urls);
        let got: Vec<(&str, Option<&str>)> = (remotes.iter())
            .map(|(name, r)| (name.as_str(), r.url.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("origin", Some("https://a/x.git")),
                ("upstream", Some("git@b:y.git")),
                ("bare", None),
            ]
        );
    }

    #[test]
    fn 远程地址_只要抓取用的_没写地址的不算() {
        let out = "origin\tgit@github.com:o/r.git (fetch)
origin\tgit@github.com:o/r.git (push)
up.stream\thttps://h/o/r (fetch)
up.stream\thttps://h/o/r (push)
bad\t (fetch)
";
        assert_eq!(
            parse_remote_urls(out.as_bytes(), false),
            [
                ("origin".to_string(), "git@github.com:o/r.git".to_string()),
                ("up.stream".to_string(), "https://h/o/r".to_string()),
            ]
        );
        assert!(parse_remote_urls(b"", false).is_empty());
        // 推送单独配了地址
        let split = "fork	https://h/a (fetch)
fork	git@h:a (push)
";
        assert_eq!(parse_remote_urls(split.as_bytes(), true)[0].1, "git@h:a");
    }

    #[test]
    fn 最近的提交_说明里有制表符也对() {
        let last = parse_last(b"1700000000\tfix:\tthe tab\n").unwrap();
        assert_eq!(last.time, 1_700_000_000);
        assert_eq!(last.subject, "fix:\tthe tab");
        assert_eq!(parse_last(b""), None);
    }

    #[test]
    fn 计数_一个文件两边都有各算一次() {
        let entry = |staged, unstaged| Entry {
            path: "a".into(),
            orig_path: None,
            staged,
            unstaged,
            submodule: false,
            index: None,
        };
        let counts = Counts::of(&[
            entry(Some(Kind::Modified), Some(Kind::Modified)),
            entry(None, Some(Kind::Untracked)),
            entry(None, Some(Kind::Conflicted)),
            entry(Some(Kind::Added), None),
        ]);
        assert_eq!(
            counts,
            Counts {
                staged: 2,
                unstaged: 1,
                untracked: 1,
                conflicted: 1
            }
        );
    }

    #[test]
    fn 历史版本_引用或_head_变了就变() {
        let a = history_key(b"refs/heads/main\x1fabc\n", "abc");
        assert_eq!(a, history_key(b"refs/heads/main\x1fabc\n", "abc"));
        assert_ne!(a, history_key(b"refs/heads/main\x1fabd\n", "abc"));
        assert_ne!(a, history_key(b"refs/heads/main\x1fabc\n", "abd"));
    }
}
