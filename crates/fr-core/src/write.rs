//! 写（第 3 期后半）：一个写操作一个方法（`repo.index.stage` 等）。kuaid 在后台做，同一个 git 目录
//! 一次一个，进度和结果记在操作上（[`crate::operation`]，跑过的命令在 `steps`）。参数都有 `repo`，
//! 可带写前核对 [`Expect`]。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 写前核对，在 kuaid 的锁里、动手之前做：对不上什么都不做，结果是 `changed`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Expect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Head>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revs: Vec<Rev>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// 暂存了什么（[`staged_digest`]）：提交前核对，提交的是审过的那一份
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    /// 没有停在一半的操作（合并、变基、挑拣、还原、`git am`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle: bool,
}

impl Expect {
    pub fn is_empty(&self) -> bool {
        self.head.is_none()
            && self.revs.is_empty()
            && self.content.is_none()
            && self.staged.is_none()
            && !self.idle
    }
}

/// HEAD 和暂存了的文件（路径、原路径、怎么改的、暂存区里的对象）的散列，只用来比是不是一样。
pub fn staged_digest<'a>(
    head: Option<&str>,
    entries: impl Iterator<Item = &'a crate::status::Entry>,
) -> String {
    let mut staged: Vec<_> = entries
        .filter(|e| e.staged.is_some())
        .map(|e| (&e.path, &e.orig_path, e.staged, &e.index))
        .collect();
    staged.sort_by(|a, b| a.0.cmp(b.0));
    let text = serde_json::to_vec(&(head, staged)).unwrap_or_default();
    crate::repo::digest([text.as_slice()])
}

/// HEAD 的样子：在哪个分支（`refs/heads/…`，分离的为空）、指向哪个提交（还没有提交的为空）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// 一个写法（引用、`stash@{2}`）现在指向的提交；`id` 为空表示应该不存在。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rev {
    pub rev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// 几个文件的内容和确认时一样：`token` 是那时 `repo.fingerprint` 回的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untracked: Vec<String>,
    pub token: String,
}

/// `repo.fingerprint`：几个文件现在内容的指纹（回 `{token}`），只用来比较前后两次是否一样。已跟踪的
/// 看工作区对暂存区的差异（丢弃、覆盖会去掉的正是它），未跟踪的看文件列表（目录展开）和内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintAsk {
    pub repo: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untracked: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub token: String,
}

/// 一个写请求：哪个仓库、写前核对、写什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteAsk {
    pub repo: String,
    pub expect: Expect,
    pub write: Write,
    /// 随请求带的字节（补丁、要写进文件的内容），见各操作
    pub payload: Vec<u8>,
}

/// 声明写的种类：变体、参数的结构、方法名，一处写全。
macro_rules! writes {
    ($($(#[$doc:meta])* $variant:ident($ty:ty) = $method:literal,)*) => {
        /// 写什么。一种一个方法（[`Write::method`]），参数是里面那个结构的字段。
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Write {
            $($(#[$doc])* $variant($ty),)*
        }

        /// 写的方法。
        pub const METHODS: &[&str] = &[$($method,)*];

        impl Write {
            pub fn method(&self) -> &'static str {
                match self {
                    $(Write::$variant(_) => $method,)*
                }
            }

            fn params(&self) -> serde_json::Result<Value> {
                match self {
                    $(Write::$variant(it) => serde_json::to_value(it),)*
                }
            }

            fn read(method: &str, params: &Value) -> Option<serde_json::Result<Write>> {
                Some(match method {
                    $($method => <$ty>::deserialize(params).map(Write::$variant),)*
                    _ => return None,
                })
            }
        }
    };
}

writes! {
    Stage(Stage) = "repo.index.stage",
    Unstage(Unstage) = "repo.index.unstage",
    Discard(Discard) = "repo.index.discard",
    Apply(Apply) = "repo.index.apply",
    UndoOverwrite(UndoOverwrite) = "repo.undo.overwrite",
    Commit(Commit) = "repo.commit.create",
    BranchCreate(BranchCreate) = "repo.branch.create",
    Checkout(Checkout) = "repo.branch.checkout",
    BranchRename(BranchRename) = "repo.branch.rename",
    BranchDelete(Names) = "repo.branch.delete",
    Upstream(Upstream) = "repo.branch.upstream",
    TagCreate(TagCreate) = "repo.tag.create",
    TagDelete(Names) = "repo.tag.delete",
    StashPush(StashPush) = "repo.stash.push",
    StashApply(StashTarget) = "repo.stash.apply",
    StashPop(StashTarget) = "repo.stash.pop",
    StashDrop(StashTarget) = "repo.stash.drop",
    StashRename(StashRename) = "repo.stash.rename",
    StashBranch(StashBranch) = "repo.stash.branch",
    WorktreeCreate(WorktreeCreate) = "repo.worktree.create",
    WorktreeDelete(WorktreeDelete) = "repo.worktree.delete",
    WorktreePrune(Nothing) = "repo.worktree.prune",
    WorktreeLock(WorktreeLock) = "repo.worktree.lock",
    RemoteCreate(RemoteCreate) = "repo.remote.create",
    RemoteUpdate(RemoteUpdate) = "repo.remote.update",
    RemoteDelete(Name) = "repo.remote.delete",
    IdentSet(IdentSet) = "repo.ident.set",
    IgnoreAdd(IgnoreAdd) = "repo.ignore.add",
    SubmoduleUpdate(SubmoduleUpdate) = "repo.submodule.update",
    Merge(Merge) = "repo.merge",
    Rebase(Rebase) = "repo.rebase",
    Curate(Curate) = "repo.rebase.curate",
    Fixup(Fixup) = "repo.commit.fixup",
    CherryPick(Picks) = "repo.cherry_pick",
    Revert(Picks) = "repo.revert",
    Reset(Reset) = "repo.reset",
    Continue(Continue) = "repo.op.continue",
    Skip(OpState) = "repo.op.skip",
    Abort(OpState) = "repo.op.abort",
    ConflictTake(ConflictTake) = "repo.conflict.take",
    ConflictReopen(ConflictFile) = "repo.conflict.reopen",
    ConflictSave(ConflictSave) = "repo.conflict.save",
    PatchApply(PatchApply) = "repo.patch.apply",
    FileRestore(FileRestore) = "repo.file.restore",
    Fetch(Fetch) = "repo.remote.fetch",
    Pull(Pull) = "repo.branch.pull",
    FastForward(FastForward) = "repo.branch.fast_forward",
    Push(Push) = "repo.push",
    Custom(Custom) = "repo.custom.run",
}

/// [`Write::Stage`]：暂存这几个路径（含删除）；没给 `paths` 是全部，`tracked_only` 时只要已跟踪的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tracked_only: bool,
}

/// [`Write::Unstage`]：取消暂存这几个路径（改名的把原路径也给上）；没给 `paths` 是全部。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unstage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
}

/// [`Write::Discard`]：丢弃工作区里的改动（已跟踪的放回暂存区里的样子，未跟踪的删掉）。先存一份，
/// 结果的 `data` 是 `{overwritten}`（[`Overwritten`]，撤销用）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discard {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked: Vec<String>,
    /// 未跟踪的文件、目录（目录以 `/` 结尾，连里面的一起删）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untracked: Vec<String>,
}

/// [`Write::Apply`]：按显示的那份改动（`repo.diff` 读的）暂存、取消暂存、丢弃整块或几行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apply {
    pub action: ApplyAction,
    /// 那份改动怎么比的：同 `repo.diff` 的 `from`、`to`、`paths`、`context`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<crate::repo::End>,
    pub to: crate::repo::End,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    /// `repo.diff` 回的 `rev`：对不上说明改动变了，不做
    pub rev: String,
    /// 整块：第几块；不给是 `lines`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk: Option<usize>,
    /// 选中的行：（第几块，块里第几行）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyAction {
    Stage,
    Unstage,
    /// 从工作区丢弃：先存一份，结果同 [`Discard`]
    Discard,
}

/// 覆盖工作区文件之前存的样子（丢弃、恢复文件、应用补丁的结果 `data.overwritten`）：撤销用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overwritten {
    pub files: Vec<String>,
    pub before: Vec<crate::workfile::Snap>,
    pub after: Vec<crate::workfile::Snap>,
    /// 带着冲突做上的（应用补丁）：撤销时先清掉这些文件的冲突状态
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmerge: bool,
    /// 连暂存区一起改了：撤销时暂存区也放回去
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub staged: bool,
    /// 做完时这些文件在暂存区里的样子（散列）：撤销前核对
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    /// 连暂存区一起改的：做之前这些文件在暂存区里的条目（`git ls-files -s -z` 的输出）。撤销时照它放回，
    /// 模式也回去；旧版不写、不带回来，没有时照工作区更新暂存区
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_before: Option<String>,
    /// 比 `before`、`after` 细的样子（可执行位、符号链接，见 [`crate::workfile::Shot`]）。旧版不写、
    /// 也不带回来：没有时照 `before`、`after` 撤销
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shots: Option<Shots>,
}

/// [`Overwritten::shots`]：做之前、做完时各文件细的样子。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shots {
    pub before: Vec<crate::workfile::Shot>,
    pub after: Vec<crate::workfile::Shot>,
}

impl Overwritten {
    /// 各文件做之前、做完时的样子：有细的用细的。
    pub fn shots(&self) -> (Vec<crate::workfile::Shot>, Vec<crate::workfile::Shot>) {
        use crate::workfile::Shot;
        match &self.shots {
            Some(shots)
                if shots.before.len() == self.files.len()
                    && shots.after.len() == self.files.len() =>
            {
                (shots.before.clone(), shots.after.clone())
            }
            _ => (
                self.before.iter().map(Shot::from_snap).collect(),
                self.after.iter().map(Shot::from_snap).collect(),
            ),
        }
    }

    /// 变了、却放不回去的文件数（目录这类存不了的）。
    pub fn lost(&self) -> usize {
        use crate::workfile::Shot;
        let (before, after) = self.shots();
        (before.iter().zip(&after))
            .filter(|(b, a)| b != a && (**b == Shot::Unknown || **a == Shot::Unknown))
            .count()
    }
}

/// [`Write::UndoOverwrite`]：撤销一次覆盖。改了的文件都还是做完时的样子（暂存区也是）才放回，
/// 有一处对不上就都不动（`changed`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoOverwrite {
    pub record: Overwritten,
}

/// [`Write::Commit`]：提交暂存区；结果的 `data` 是 `{id}`（新提交）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub message: String,
    /// 修改上次提交
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub amend: bool,
    /// 跳过钩子
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_verify: bool,
}

/// 几个名字（[`Write::BranchDelete`] 是 `force` 时不管合没合并都删）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    pub names: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
}

/// 一个名字（远程）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Name {
    pub name: String,
}

/// 没有参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nothing {}

/// [`Write::BranchCreate`]：从 `start`（不给是 HEAD）新建分支 `name`；`checkout` 时建完切过去，
/// `stash` 同 [`Checkout::stash`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchCreate {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checkout: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stash: bool,
}

/// [`Write::Checkout`]：切到分支 `target`；给了 `track`（远程分支）是新建跟踪它的本地分支 `target`；
/// `detach` 是分离检出（`target` 可以是任意写法）。`stash` 时先把工作区的改动贮藏起来，切完（没切成
/// 也）放回去：结果的 `data.restore` 是 `done`、`unstaged`（暂存的放回到了工作区）、`conflict`
/// （放回有冲突，贮藏留着，`data.error` 是 git 的原话）；放回了却没删掉贮藏时 `data.kept` 为真。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detach: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stash: bool,
}

/// [`Write::BranchRename`]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRename {
    pub from: String,
    pub to: String,
}

/// [`Write::Upstream`]：当前分支的上游设成 `upstream`（`远程/分支`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    pub upstream: String,
}

/// [`Write::TagCreate`]：给了 `message` 是附注标签；给了 `push`（远程）建完推送上去（联网，可以取消）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagCreate {
    pub name: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<String>,
}

/// [`Write::StashPush`]：给了 `paths` 只贮藏这几个（改名的带上原路径），给了 `mode` 按它对待暂存区。
/// 结果的 `data.saved` 是存没存下东西（没有改动时 git 也成功退出）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashPush {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_untracked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<crate::stash::Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
}

/// 一条贮藏（`stash@{n}`）。编号会挪：配合写前核对的 `revs` 确认还是那一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashTarget {
    pub stash: String,
}

/// [`Write::StashRename`]：按新的说明再存一份（同一个提交）、再删掉旧的，新的排在最前面。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashRename {
    pub stash: String,
    pub message: String,
}

/// [`Write::StashBranch`]：从贮藏时的提交新建分支 `branch` 并切过去，放回改动，成了删掉贮藏。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashBranch {
    pub stash: String,
    pub branch: String,
}

/// [`Write::WorktreeCreate`]：在 `path` 建工作树，检出已有的分支 `branch`，或从 `base` 新建分支
/// `new_branch`。结果的 `data.path` 是建好的工作树在哪（照 git 列出来的写法）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreate {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// [`Write::WorktreeDelete`]：`force` 时有改动也删。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeDelete {
    pub path: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
}

/// [`Write::WorktreeLock`]：`lock` 为假是解锁。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeLock {
    pub path: String,
    pub lock: bool,
}

/// [`Write::RemoteCreate`]：`fetch` 时添加后接着获取它（联网，可以取消）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCreate {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fetch: bool,
}

/// [`Write::RemoteUpdate`]：改地址；`clear_push` 时去掉单独配的推送地址。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteUpdate {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_push: bool,
}

/// [`Write::IdentSet`]：提交作者；`global` 时写进用户的全局配置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentSet {
    pub name: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub global: bool,
}

/// [`Write::IgnoreAdd`]：把 `path`（相对仓库根）加进根目录的 `.gitignore`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoreAdd {
    pub path: String,
}

/// [`Write::SubmoduleUpdate`]：初始化、更新子模块（递归）；给了 `path` 只更新它。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// [`Write::Merge`]：把 `rev` 合进当前分支。结果的 `data.result`：`merged`（生成了合并提交或快进了）、
/// `up_to_date`（已经包含了）、`stopped`（`no_commit`：停在提交前）、`squashed`（改动放进了暂存区，
/// 等着提交）；`data.head` 是做完时的 HEAD。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merge {
    pub rev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<MergeMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_commit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMode {
    /// 始终生成合并提交
    NoFf,
    /// 只快进
    FfOnly,
    /// 压缩合并：改动放进暂存区，不记合并关系
    Squash,
}

/// [`Write::Rebase`]：把当前分支变基到 `onto`。有改动时 git 先贮藏、做完放回（`--autostash`）。
/// `data.head` 是做完时的 HEAD。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rebase {
    pub onto: String,
}

/// [`Write::Curate`]：整理提交，按 `items`（旧的在前）重做 `base` 之后的提交。`original` 是确认时
/// `base..HEAD` 的提交（新的在前），对不上不做（别处又提交了，照旧清单会把新提交丢掉）；`moved`
/// 是跟着一起移动的分支（它指着的提交，完整引用名），确认后又动了、或者在别的工作树里检出了也不做。
/// `data.head` 是做完时的 HEAD，`data.refs` 是 `moved` 的分支现在在哪（`[[引用名, 提交]]`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Curate {
    pub base: String,
    pub items: Vec<crate::rebase::Item>,
    pub original: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<(String, String)>,
}

/// [`Write::Fixup`]：暂存的改动并进更早的提交 `target`（先提交成 fixup，再按 `--autosquash` 变基）。
/// `data.head` 是做完时的 HEAD。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fixup {
    pub target: String,
}

/// [`Write::CherryPick`]、[`Write::Revert`]：按给的先后做；`mainline` 时合并提交相对第一个父提交。
/// `data.head` 是做完时的 HEAD。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picks {
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mainline: bool,
}

/// [`Write::Reset`]：当前分支（分离的 HEAD）挪到 `target`；`refs` 是跟着挪的别的分支（引用名，挪到哪，
/// 现在应在哪），有一个不在那里就都不做（`changed`；撤销用）。`data.head` 是做完时的 HEAD。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reset {
    pub target: String,
    pub mode: ResetMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetMode {
    /// 改动留在暂存区
    Soft,
    /// 改动留在工作区
    Mixed,
    /// 丢掉改动
    Hard,
    /// 只挪分支和暂存区，没提交的改动留着；会被盖掉时 git 拒绝
    Keep,
}

/// 确认时停在一半的是什么操作：现在不是它就不做（`changed`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpState {
    pub op: crate::state::InProgress,
    /// 变基停在哪个提交上（[`crate::rebase::Paused::stopped`]）：给了就核对，同一次变基走到了别的
    /// 提交也不做。旧版 kuaid 不认，只比 `op`（HEAD 另由 [`Expect::head`] 核对）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// [`Write::Continue`]：接着做停在一半的操作。合并是提交，`message` 是提交说明（不给用 git 准备的）。
/// `data.head` 是做完时的 HEAD；变基一并移动的分支现在在哪在 `data.refs`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continue {
    pub op: crate::state::InProgress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 同 [`OpState::at`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// [`Write::ConflictTake`]：有冲突的文件整个取一边，标记为已解决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictTake {
    pub path: String,
    pub side: Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Ours,
    Theirs,
}

/// [`Write::ConflictReopen`]：解决过的文件恢复成冲突状态（带冲突标记）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictFile {
    pub path: String,
}

/// [`Write::ConflictSave`]：合并编辑器的结果（载荷）写进 `path`，标记为已解决。`hash` 是打开时文件的
/// 散列（`hash-object --no-filters`）：文件被别的程序改过就不写（`changed`）。`write_only` 时只写回、
/// 不标记（外部合并工具的结果可能还带冲突标记，用户核对后自己标记）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictSave {
    pub path: String,
    pub hash: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub write_only: bool,
}

/// [`Write::PatchApply`]：应用补丁（载荷）。`commits` 时作为提交应用（`git am`），没成中止，仓库回到
/// 原样，`data.head` 是做完时的 HEAD；不然只应用改动（`index` 连暂存区，`three_way` 合不上时三方合并、
/// 留下冲突），先存下 `files` 的样子，结果同 [`Discard`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchApply {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub commits: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub index: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub three_way: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// [`Write::FileRestore`]：工作区里的 `path` 恢复成提交 `commit`（`before` 时是它之前）的版本，目标
/// 版本里没有（`exists` 为假）就删掉；`renamed_from` 是改名前的路径，一起恢复成改名前的样子。先存下
/// 原来的样子，结果同 [`Discard`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRestore {
    pub path: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
    pub exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

/// [`Write::Fetch`]：获取。没给 `remote` 取全部远程；`prune` 时远程上删了的分支，本地的远程分支也
/// 删掉。`background` 是后台的（自动获取、强推前看一眼远程）：不问密码（要密码的算失败）、不报进度，
/// 仓库正忙就不做（`cancelled`），别的写来了停下让路。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prune: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// 只取 `remote` 上的这一个提交，不更新远程分支、不取标签：别的仓库来的合并请求，这个远程的分支里没有它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// [`Write::Pull`]：拉取当前分支：获取一次，再照 `mode` 并进来（不给照配置，见 [`crate::pull`]）。
/// `upstream`（`远程/分支`）先设为上游；`autostash` 时未提交的改动先收起来、做完放回。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pull {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PullMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autostash: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullMode {
    Rebase,
    FfOnly,
}

/// [`Write::FastForward`]：把不是当前的本地分支 `name` 快进到 `remote` 上的 `branch`（先获取），工作区
/// 不动。本地有远程没有的提交、在哪个工作树里检出着的不动。`data.result`：`up_to_date`、
/// `fast_forwarded`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FastForward {
    pub name: String,
    pub remote: String,
    pub branch: String,
}

/// [`Write::Push`]：推送，一组一条 `git push`，依次推，一组没成后面的不推；没有组是 `git push`（当前
/// 分支推到上游）。`no_verify` 跳过 pre-push 钩子。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Push {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<PushTo>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_verify: bool,
}

impl Push {
    /// 一次推送推的是什么，给人看：每个远程一段，「main → origin」「删除 origin 的 x」「全部标签 → origin」。
    /// 没写引用的是按 Git 配置推当前分支。
    pub fn summary(&self, branch: Option<&str>) -> String {
        let short = |r: &str| {
            let r = r.trim_start_matches('+');
            (r.strip_prefix("refs/heads/")
                .or_else(|| r.strip_prefix("refs/tags/")))
            .unwrap_or(r)
            .to_string()
        };
        let mut parts: Vec<String> = Vec::new();
        for to in &self.to {
            let remote = to.remote.as_str();
            if to.refs.is_empty() && !to.tags {
                parts.push(match branch {
                    Some(branch) => crate::tf!("{src} → {remote}", src = branch, remote),
                    None => crate::tf!("当前分支 → {remote}", remote),
                });
            }
            for spec in &to.refs {
                let (src, dst) = spec.split_once(':').unwrap_or((spec, spec));
                parts.push(match src.is_empty() {
                    true => crate::tf!("删除 {remote} 的 {name}", remote, name = short(dst)),
                    false if short(src) == short(dst) => {
                        crate::tf!("{src} → {remote}", src = short(src), remote)
                    }
                    false => crate::tf!(
                        "{src} → {remote} 的 {name}",
                        src = short(src),
                        remote,
                        name = short(dst)
                    ),
                });
            }
            if to.tags {
                parts.push(crate::tf!("全部标签 → {remote}", remote));
            }
        }
        parts.join(crate::i18n::tr("；"))
    }
}

/// 推到一个远程的：`refs` 是完整引用名，`本地:远程`（本地空着是删除远程的），或只写一个（推到同名的）；
/// `tags` 推全部标签；`set_upstream` 设为上游；`lease` 是强推（`--force-with-lease`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushTo {
    pub remote: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tags: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_upstream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<Lease>,
}

/// 强推的租约：远程上的引用 `name`（完整引用名）推之前应指向 `id`（空表示应不存在），不是就拒绝。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub name: String,
    #[serde(default)]
    pub id: String,
}

/// [`Write::Custom`]：在仓库根目录用 sh 跑一条命令（自定义命令的「在后台运行」）。按联网的一步跑：
/// 可以取消，连同子进程一起结束；输出在 `steps` 里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Custom {
    pub command: String,
}

/// `repo.clone`（不是在仓库里写，不排队）：克隆 `url` 到 `parent` 下的 `name`，`parent` 不在就建出来。
/// 回操作的流（同写），成了 `data.root` 是克隆出的仓库根；没成、取消时删掉这次建的目录（原来就在的空
/// 目录只清里面的）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneAsk {
    pub parent: String,
    pub url: String,
    pub name: String,
}

impl Write {
    /// 有联网、或者输出要边做边看的步骤（获取、推送、钩子）：底部的「输出」实时显示。
    pub fn live(&self) -> bool {
        match self {
            // 提交：钩子可能跑很久
            Write::Commit(_) | Write::SubmoduleUpdate(_) | Write::Fixup(_) => true,
            Write::Pull(_) | Write::FastForward(_) | Write::Push(_) | Write::Custom(_) => true,
            Write::Fetch(it) => !it.background,
            Write::RemoteCreate(it) => it.fetch,
            Write::TagCreate(it) => it.push.is_some(),
            _ => false,
        }
    }

    /// 是推送：做到一半和 kuaid 的连接断了，结果未知。
    pub fn push(&self) -> bool {
        match self {
            Write::Push(_) => true,
            Write::TagCreate(it) => it.push.is_some(),
            _ => false,
        }
    }
}

impl WriteAsk {
    pub fn new(repo: impl Into<String>, write: Write) -> WriteAsk {
        WriteAsk {
            repo: repo.into(),
            expect: Expect::default(),
            write,
            payload: Vec::new(),
        }
    }

    pub fn expect(self, expect: Expect) -> WriteAsk {
        WriteAsk { expect, ..self }
    }

    pub fn payload(self, payload: Vec<u8>) -> WriteAsk {
        WriteAsk { payload, ..self }
    }

    /// 请求的方法和参数。
    pub fn request(&self) -> serde_json::Result<(&'static str, Value)> {
        let mut params = self.write.params()?;
        let Value::Object(map) = &mut params else {
            return Err(serde::ser::Error::custom("params"));
        };
        map.insert("repo".into(), Value::String(self.repo.clone()));
        if !self.expect.is_empty() {
            map.insert("expect".into(), serde_json::to_value(&self.expect)?);
        }
        Ok((self.write.method(), params))
    }

    /// 从方法、参数和载荷读回来；不是写的方法回 None。
    pub fn parse(
        method: &str,
        params: Value,
        payload: Vec<u8>,
    ) -> Option<serde_json::Result<WriteAsk>> {
        #[derive(Deserialize)]
        struct Envelope {
            repo: String,
            #[serde(default)]
            expect: Expect,
        }
        let write = Write::read(method, &params)?;
        Some(write.and_then(|write| {
            let Envelope { repo, expect } = Envelope::deserialize(&params)?;
            Ok(WriteAsk {
                repo,
                expect,
                write,
                payload,
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 写请求来回一样() {
        let ask = WriteAsk::new(
            "/r",
            Write::Stage(Stage {
                paths: Some(vec!["a b".into()]),
                tracked_only: false,
            }),
        )
        .expect(Expect {
            head: Some(Head {
                branch: Some("refs/heads/main".into()),
                id: None,
            }),
            ..Default::default()
        });
        let (method, params) = ask.request().unwrap();
        assert_eq!(method, "repo.index.stage");
        assert_eq!(params["repo"], "/r");
        assert_eq!(params["paths"][0], "a b");
        assert_eq!(
            WriteAsk::parse(method, params, Vec::new())
                .unwrap()
                .unwrap(),
            ask
        );
        // 没有核对时不带 expect；全部暂存不带 paths
        let all = WriteAsk::new("/r", Write::Unstage(Unstage::default()));
        let (method, params) = all.request().unwrap();
        assert_eq!(params, serde_json::json!({"repo": "/r"}));
        assert_eq!(
            WriteAsk::parse(method, params, Vec::new())
                .unwrap()
                .unwrap(),
            all
        );
        assert!(WriteAsk::parse("repo.diff", serde_json::json!({}), Vec::new()).is_none());
        assert!(
            WriteAsk::parse("repo.index.stage", serde_json::json!({}), Vec::new())
                .unwrap()
                .is_err()
        );
    }
}
