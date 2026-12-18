//! Git 页：一个仓库的状态（订阅主题 `repo` 推来的），和界面要画的那几份：头部、改动的文件、分支树。
//! 写操作照「核心给方法名和参数，界面去调」：这里只拼请求（[`fr_core::write::WriteAsk`]）。

use anyhow::{Result, bail};
use fr_core::events::{Event, Items};
use fr_core::i18n::tr;
use fr_core::refs::Branch;
use fr_core::repo::{DiffAsk, End, Head, Snapshot};
use fr_core::state::InProgress;
use fr_core::status::{Entry, Kind};
use fr_core::tf;
use fr_core::write::{self, Expect, Write, WriteAsk};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::start::Call;

/// 一个打开着的仓库。
#[derive(Default)]
pub struct RepoState {
    /// 工作树的根（主机上的路径）
    pub path: String,
    items: Items,
    snap: Snapshot,
    /// 收到过快照了
    ready: bool,
}

/// 顶栏、左栏要的头部。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeadView {
    /// 还没收到第一份
    pub ready: bool,
    /// 顶栏写的：分支名；分离的 HEAD 是提交号的前 7 位；还没有提交的是空的
    pub label: String,
    /// 顶栏分支按钮上的字（同电脑版 `head.rs`）：分支名、「分离的 HEAD（8 位）」、「暂无提交」，还没读到是「…」
    pub button: String,
    pub detached: bool,
    #[serde(flatten)]
    pub head: Head,
    /// 贮藏的版本：变了提交图（画着贮藏时）要重读
    pub stash: String,
    /// 整理停在要拆分的提交上、改动还没放回工作区（见 [`fr_core::rebase::Paused::split_pending`]）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub split_pending: bool,
}

/// 停在一半的合并、变基、挑拣、还原：顶栏下面那一条。句子和电脑版同一套。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BannerView {
    pub op: InProgress,
    /// 叫什么：「整理提交」起的变基叫「整理」
    pub name: String,
    /// 变基停在的提交，写的时候 kuaid 核对
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// 「步骤 2/5」；只有一步的不写
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub text: String,
    /// 第二句（灰字）：还差什么才能继续
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
    /// 主按钮上的字：「提交合并」或「继续」
    pub go: String,
    pub can_go: bool,
    pub can_skip: bool,
    /// 有冲突的文件数
    pub conflicts: usize,
}

/// 在哪一栏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Unstaged,
    Staged,
}

/// 改动列表的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileRow {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// 文件名
    pub name: String,
    /// 所在目录（相对仓库根，不带末尾的 `/`；根目录是空的）
    pub dir: String,
    pub kind: Kind,
    /// 方块里的字母
    pub letter: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub submodule: bool,
    /// 另一栏里也有它（暂存了一部分）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangesView {
    pub unstaged: Vec<FileRow>,
    pub staged: Vec<FileRow>,
    /// 过滤之前各有几个
    pub unstaged_total: usize,
    pub staged_total: usize,
    /// 过滤之前未跟踪的有几个（隐藏未跟踪的文件时说「已隐藏 n 个」）
    pub untracked: usize,
    /// 有冲突的有几个
    pub conflicted: u32,
    /// 改动的文件太多，只列了前面的：提交框下面写的那句话
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

/// 分支树的一个节点：目录，或者一个分支。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    /// 这一级的名字
    pub name: String,
    /// 分支的短名（`feat/x`、`origin/feat/x`）；目录是到这一级的前缀
    pub full: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// 是分支时有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<Branch>,
    /// 是标签时有（标签树）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<fr_core::refs::Tag>,
    /// 里面有几个分支（目录）
    #[serde(skip_serializing_if = "is_zero")]
    pub count: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RemoteNode {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 默认分支
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// 配置里有（没有的只是远程分支名里带着，只能复制名字）
    pub configured: bool,
    /// 下面有几个（过滤后的）远程分支
    pub count: usize,
    pub children: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StashRow {
    pub selector: String,
    pub target: String,
    pub time: i64,
    /// 列表里写的：自己起的说明，没起的是 git 写的那句
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorktreeRow {
    pub path: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 是打开着的这一个
    pub here: bool,
}

/// 工作树总览的一行（同电脑版 `worktrees.rs`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorktreeView {
    #[serde(flatten)]
    pub tree: fr_core::worktree::Worktree,
    /// 显示的名字：主工作树叫「主工作树」，别的是目录名
    pub name: String,
    /// 目录按这边的写法：本机的 Windows 路径用反斜杠，和单独打开它时一样（git 给的都是正斜杠）
    pub dir: String,
    /// 写短的位置（仓库里面的写相对路径，仓库旁边的写 `../…`）
    pub short: String,
    /// 哪个命令行工具建的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made_by: Option<&'static str>,
    /// 就是打开着的这一个
    pub here: bool,
}

/// 左栏的分支、远程、标签、贮藏。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RefsView {
    pub branches: Vec<Node>,
    pub remotes: Vec<RemoteNode>,
    pub tags: Vec<fr_core::refs::Tag>,
    pub stashes: Vec<StashRow>,
    pub submodules: Vec<String>,
    pub worktrees: Vec<WorktreeRow>,
    /// 标签按 `/` 排成的树（左栏用）
    pub tag_tree: Vec<Node>,
    /// 所有本地分支的名字（不过滤，按 git 的顺序）：顶栏的分支菜单
    pub branch_names: Vec<String>,
    /// 过滤之前各有几个
    pub branch_total: usize,
    pub tag_total: usize,
    /// 过滤后各有几个（左栏分组标题上的数）
    pub branch_count: usize,
    pub remote_count: usize,
}

impl RepoState {
    pub fn new(path: &str) -> RepoState {
        RepoState {
            path: path.to_string(),
            ..Default::default()
        }
    }

    /// 订阅它要调的（流）。
    pub fn subscribe(&self) -> Call {
        Call {
            method: "events.subscribe",
            params: json!({"topics": ["repo"], "repo": self.path}),
        }
    }

    /// 订阅推来的一条。
    pub fn apply(&mut self, event: Event) -> Result<()> {
        self.items.apply(event)?;
        self.snap = Snapshot::from_items(&self.items)?;
        self.ready = true;
        Ok(())
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snap
    }

    pub fn head(&self) -> HeadView {
        let head = self.snap.head.clone();
        let label = match (&head.branch, &head.head) {
            (Some(branch), _) => branch.clone(),
            (None, Some(commit)) => commit.chars().take(7).collect(),
            (None, None) => String::new(),
        };
        let button = match (self.ready, &head.branch, &head.head) {
            (false, _, _) => "…".to_string(),
            (true, Some(branch), _) => branch.clone(),
            (true, None, Some(commit)) => tf!(
                "分离的 HEAD（{head}）",
                head = commit.chars().take(8).collect::<String>()
            ),
            (true, None, None) => tr("暂无提交").to_string(),
        };
        HeadView {
            ready: self.ready,
            label,
            button,
            detached: head.branch.is_none() && head.head.is_some(),
            head,
            stash: fr_core::repo::digest([
                fr_core::refs::stash_key(&self.snap.refs.stashes).as_bytes()
            ]),
            split_pending: (self.snap.head.rebase.as_ref())
                .is_some_and(fr_core::rebase::Paused::split_pending),
        }
    }

    /// 工作树总览：所有工作树（主工作树在前）。
    pub fn worktree_list(&self) -> Vec<WorktreeView> {
        let windows = self.path.contains('\\');
        let here = |path: &str| match windows {
            true => path.replace('/', "\\"),
            false => path.to_string(),
        };
        (self.snap.worktrees.iter())
            .map(|tree| WorktreeView {
                name: match tree.main {
                    true => tr("主工作树").to_string(),
                    false => tree.name().to_string(),
                },
                dir: here(&tree.path),
                short: here(&fr_core::worktree::short_path(&tree.path, &self.path)),
                made_by: fr_core::worktree::made_by(&tree.path),
                here: fr_core::worktree::same_path(&tree.path, &self.path),
                tree: tree.clone(),
            })
            .collect()
    }

    /// 停在一半的操作；没有就是 `None`。停下修改（清单里的 `edit`、`break`）时 `op` 是空的，只有
    /// `rebase`，也算变基。
    pub fn banner(&self) -> Option<BannerView> {
        let head = &self.snap.head;
        let state = match (head.op, &head.rebase) {
            (Some(op), _) => op,
            (None, Some(_)) => InProgress::Rebase,
            (None, None) => return None,
        };
        let entries = &self.snap.status.entries;
        let conflicts = (entries.iter())
            .filter(|e| e.unstaged == Some(Kind::Conflicted))
            .count();
        let staged = entries.iter().any(|e| e.staged.is_some());
        // 已跟踪文件里没暂存的改动：停下修改时有它，`rebase --continue` 不肯往下走
        let unstaged = (entries.iter())
            .filter(|e| {
                e.unstaged
                    .is_some_and(|kind| kind != Kind::Untracked && kind != Kind::Conflicted)
            })
            .count();
        let paused = head.rebase.as_ref().filter(|_| state == InProgress::Rebase);
        let name = match paused {
            Some(paused) if paused.curating => tr("整理"),
            _ => state.name(),
        };
        let go = match state {
            InProgress::Merge => tr("提交合并"),
            _ => tr("继续"),
        };
        let stopped: String = paused
            .and_then(|p| p.stopped.as_deref())
            .map(|id| id.chars().take(8).collect())
            .unwrap_or_default();
        let pending = || match unstaged {
            0 => None,
            unstaged => Some(tf!(
                "{unstaged} 个文件有未暂存改动。请暂存或丢弃。",
                unstaged
            )),
        };
        let mut more = None;
        let (text, can_go, can_skip) = if conflicts > 0 {
            let text = tf!(
                "{name}已暂停：{conflicts} 个文件有冲突。请在「本地修改」中解决后点击「{go}」。",
                name,
                conflicts,
                go
            );
            (text, false, true)
        } else if paused.is_some_and(|p| p.splitting()) {
            // 拆分：改动放回工作区、分批提交，都提交完才能继续
            more = Some(match unstaged > 0 || staged {
                false => tr("改动已全部提交。").to_string(),
                true => tr("还有改动未提交。").to_string(),
            });
            let text = tf!(
                "整理已暂停：{id} 的改动已恢复至「本地修改」。请分批提交后继续。",
                id = stopped
            );
            (text, unstaged == 0 && !staged, false)
        } else if paused.is_some_and(|p| p.amend.is_some()) {
            more = pending();
            let text = tf!(
                "{name}已暂停于 {id}。暂存改动后点击「继续」，即可并入该提交。",
                name,
                id = stopped
            );
            (text, unstaged == 0, false)
        } else if paused.is_some_and(|p| p.stopped.is_none()) {
            more = pending();
            // 改说明那行被提交钩子拒绝：git 不会重跑，继续就保留旧说明
            if paused.is_some_and(|p| p.reword_failed) {
                more = Some(tr("钩子拒绝新说明。继续将保留原说明。").to_string());
            }
            (tf!("{name}已按清单暂停。", name), unstaged == 0, false)
        } else if !staged && state != InProgress::Merge {
            // 没有冲突、也没有暂存的改动：这个提交在当前分支上不带来任何改动（内容已经有了）
            (tf!("{name}已暂停：提交内容已存在。", name), false, true)
        } else if state == InProgress::Merge {
            let text = tr("冲突已全部解决。说明留空时使用默认说明。").to_string();
            (text, true, false)
        } else {
            (tf!("{name}已暂停：冲突已全部解决。", name), true, true)
        };
        let step = paused
            .and_then(|p| p.step)
            .filter(|(_, total)| *total > 1)
            .map(|(done, total)| tf!("步骤 {done}/{total}", done, total));
        Some(BannerView {
            op: state,
            name: name.to_string(),
            at: paused.and_then(|p| p.stopped.clone()),
            step,
            text,
            more,
            go: go.to_string(),
            can_go,
            can_skip: can_skip && state != InProgress::Merge,
            conflicts,
        })
    }

    /// 改动的文件，分两栏；`filter` 按路径过滤（不分大小写）。
    pub fn changes(&self, filter: &str) -> ChangesView {
        let needle = filter.trim().to_lowercase();
        let entries = &self.snap.status.entries;
        let keep =
            |entry: &&Entry| needle.is_empty() || entry.path.to_lowercase().contains(&needle);
        let rows = |area: Area| -> Vec<FileRow> {
            (entries.iter())
                .filter(|entry| kind_in(entry, area).is_some())
                .filter(keep)
                .map(|entry| file_row(entry, area))
                .collect()
        };
        ChangesView {
            unstaged: rows(Area::Unstaged),
            staged: rows(Area::Staged),
            unstaged_total: entries.iter().filter(|e| e.unstaged.is_some()).count(),
            staged_total: entries.iter().filter(|e| e.staged.is_some()).count(),
            untracked: (entries.iter())
                .filter(|e| e.unstaged == Some(Kind::Untracked))
                .count(),
            conflicted: self.snap.head.counts.conflicted,
            truncated: self.snap.head.files_truncated.then(|| {
                tf!(
                    "改动的文件超过 {n} 个，只列出了前 {n} 个",
                    n = fr_core::repo::MAX_FILES
                )
            }),
        }
    }

    fn entry(&self, path: &str) -> Option<&Entry> {
        (self.snap.status.entries.iter()).find(|entry| entry.path == path)
    }

    /// 读到的分支、远程分支、标签。
    pub fn refs_snapshot(&self) -> &fr_core::refs::Refs {
        &self.snap.refs
    }

    /// 分支树、远程、标签、贮藏；`filter` 按名字过滤（不分大小写）。
    pub fn refs(&self, filter: &str) -> RefsView {
        let needle = filter.trim().to_lowercase();
        let keep = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
        let refs = &self.snap.refs;
        let branches: Vec<&Branch> = refs.branches.iter().filter(|b| keep(&b.name)).collect();
        // 远程名可能带 `/`：照名单里最长的那个认；名单里没有的按第一段
        let mut names: Vec<&str> = self.snap.remotes.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        let split = |full: &str| -> (String, String) {
            for name in &names {
                if let Some(rest) = full.strip_prefix(name).and_then(|r| r.strip_prefix('/')) {
                    return (name.to_string(), rest.to_string());
                }
            }
            match full.split_once('/') {
                Some((remote, rest)) => (remote.to_string(), rest.to_string()),
                None => (full.to_string(), String::new()),
            }
        };
        let mut remotes: Vec<RemoteNode> = (self.snap.remotes.iter())
            .map(|(name, remote)| RemoteNode {
                name: name.clone(),
                url: remote.url.clone(),
                head: remote.head.clone(),
                configured: true,
                count: 0,
                children: Vec::new(),
            })
            .collect();
        let mut by_remote: Vec<(String, Vec<(String, &Branch)>)> = Vec::new();
        for branch in refs.remotes.iter().filter(|b| keep(&b.name)) {
            let (remote, rest) = split(&branch.name);
            match by_remote.iter_mut().find(|(name, _)| *name == remote) {
                Some((_, list)) => list.push((rest, branch)),
                None => by_remote.push((remote, vec![(rest, branch)])),
            }
        }
        let mut remote_count = 0;
        for (remote, list) in by_remote {
            remote_count += list.len();
            let count = list.len();
            let children = tree(list.iter().map(|(rest, branch)| (rest.as_str(), *branch)));
            match remotes.iter_mut().find(|node| node.name == remote) {
                Some(node) => (node.children, node.count) = (children, count),
                None => remotes.push(RemoteNode {
                    name: remote,
                    url: None,
                    head: None,
                    configured: false,
                    count,
                    children,
                }),
            }
        }
        // 同电脑版：按名字排；过滤时没有匹配分支的远程不列
        remotes.sort_by(|a, b| a.name.cmp(&b.name));
        if !needle.is_empty() {
            remotes.retain(|node| !node.children.is_empty());
        }
        // 贮藏按列出来的说明过滤（同电脑版）
        let stashes = (refs.stashes.iter())
            .filter(|stash| keep(&stash_title(&stash.message)))
            .map(|stash| StashRow {
                selector: stash.selector.clone(),
                target: stash.target.clone(),
                time: stash.time,
                title: stash_title(&stash.message),
                message: stash.message.clone(),
            })
            .collect();
        let worktrees = (self.snap.worktrees.iter())
            .map(|tree| WorktreeRow {
                name: leaf(&tree.path).to_string(),
                branch: tree.branch.clone(),
                here: same_dir(&tree.path, &self.path),
                path: tree.path.clone(),
            })
            .collect();
        let tags: Vec<fr_core::refs::Tag> = (refs.tags.iter())
            .filter(|t| keep(&t.name))
            .cloned()
            .collect();
        let tag_tree = grow(
            (tags.iter())
                .map(|tag| {
                    let leaf = Node {
                        name: String::new(),
                        full: tag.name.clone(),
                        children: Vec::new(),
                        branch: None,
                        tag: Some(tag.clone()),
                        count: 0,
                    };
                    (tag.name.as_str(), leaf)
                })
                .collect(),
        );
        RefsView {
            branch_count: branches.len(),
            branches: tree(branches.iter().map(|b| (b.name.as_str(), *b))),
            remotes,
            tag_tree,
            tags,
            stashes,
            // 子模块按路径过滤（同电脑版）
            submodules: (self.snap.submodules.iter())
                .filter(|path| keep(path))
                .cloned()
                .collect(),
            worktrees,
            branch_names: refs.branches.iter().map(|b| b.name.clone()).collect(),
            branch_total: refs.branches.len(),
            tag_total: refs.tags.len(),
            remote_count,
        }
    }

    // ---------- 读 ----------

    /// 读一个文件的改动要调的（`repo.diff`，补丁在载荷里）。未跟踪的整个当新增；改名的带上原路径。
    pub fn diff_ask(&self, area: Area, path: &str, context: Option<u32>) -> Result<DiffAsk> {
        let Some(entry) = self.entry(path) else {
            bail!("no such file");
        };
        let (from, to) = match area {
            Area::Unstaged if entry.unstaged == Some(Kind::Untracked) => {
                (Some(End::Empty), End::Worktree)
            }
            Area::Unstaged => (None, End::Worktree),
            Area::Staged => (None, End::Index),
        };
        let mut ask = DiffAsk::new(self.path.clone(), to);
        ask.from = from;
        ask.paths = vec![entry.path.clone()];
        if area == Area::Staged {
            ask.paths.extend(entry.orig_path.clone());
        }
        ask.context = context;
        ask.max_bytes = Some(fr_core::repo::PATCH_VIEW_MAX.min(32 << 20));
        Ok(ask)
    }

    /// 两栏各文件增删的行数要调的两个 `repo.diff.files`：`[暂存区对 HEAD, 工作区对暂存区]`。
    pub fn counts_ask(&self) -> [Call; 2] {
        let ask = |to: End| Call {
            method: "repo.diff.files",
            params: serde_json::to_value(DiffAsk::new(self.path.clone(), to)).unwrap_or_default(),
        };
        [ask(End::Index), ask(End::Worktree)]
    }

    // ---------- 写 ----------

    fn write(&self, write: Write, expect: Expect) -> Result<Call> {
        let ask = WriteAsk::new(self.path.clone(), write).expect(expect);
        let (method, params) = ask.request()?;
        Ok(Call { method, params })
    }

    /// HEAD 还是现在这样（在哪个分支、指向哪个提交）。
    pub fn head_expect(&self) -> Expect {
        let head = &self.snap.head;
        Expect {
            head: Some(write::Head {
                branch: head.branch.as_ref().map(|b| format!("refs/heads/{b}")),
                id: head.head.clone(),
            }),
            ..Default::default()
        }
    }

    /// 暂存这几个文件（空的什么都不做）。有冲突的不在里面（暂存它等于标记为已解决，要一个一个来）：
    /// `skipped` 是跳过了几个。只点名一个冲突文件才是「标记为已解决」（同电脑版 `stage_files`）。
    pub fn stage(&self, paths: &[String]) -> Result<Staging> {
        let conflicted = |path: &String| {
            self.entry(path)
                .is_some_and(|entry| entry.unstaged == Some(Kind::Conflicted))
        };
        let one = paths.len() == 1;
        let rest: Vec<String> = (paths.iter())
            .filter(|path| one || !conflicted(path))
            .cloned()
            .collect();
        self.stage_rest(rest, paths.len())
    }

    /// 「全部暂存」（同电脑版 `stage_all`）：冲突的不跟着暂存；`tracked_only`（藏着未跟踪的文件）时
    /// 未跟踪的也不暂存。有冲突时按清单一个个列，只剩一个也不会被当成「标记为已解决」。
    pub fn stage_all(&self, tracked_only: bool) -> Result<Staging> {
        let entries = &self.snap.status.entries;
        let conflicts = (entries.iter()).any(|e| e.unstaged == Some(Kind::Conflicted));
        if !conflicts {
            let stage = Write::Stage(write::Stage {
                paths: None,
                tracked_only,
            });
            return Ok(Staging {
                call: Some(self.write(stage, Expect::default())?),
                skipped: 0,
            });
        }
        let unstaged: Vec<&Entry> = (entries.iter()).filter(|e| e.unstaged.is_some()).collect();
        let rest: Vec<String> = (unstaged.iter())
            .filter(|e| e.unstaged != Some(Kind::Conflicted))
            .filter(|e| !(tracked_only && e.unstaged == Some(Kind::Untracked)))
            .map(|e| e.path.clone())
            .collect();
        let conflicted = (unstaged.iter())
            .filter(|e| e.unstaged == Some(Kind::Conflicted))
            .count();
        let call = self.stage_rest(rest, 0)?.call;
        Ok(Staging {
            call,
            skipped: conflicted,
        })
    }

    /// 暂存 `rest`；`asked` 是一共点了几个（差的是跳过的）。
    fn stage_rest(&self, rest: Vec<String>, asked: usize) -> Result<Staging> {
        let skipped = asked.saturating_sub(rest.len());
        let call = match rest.is_empty() {
            true => None,
            false => Some(self.write(
                Write::Stage(write::Stage {
                    paths: Some(rest),
                    tracked_only: false,
                }),
                Expect::default(),
            )?),
        };
        Ok(Staging { call, skipped })
    }

    /// 取消暂存这几个文件；空的是全部。改名的把原路径也带上。
    pub fn unstage(&self, paths: &[String]) -> Result<Call> {
        let paths = match paths.is_empty() {
            true => None,
            false => Some(
                (paths.iter())
                    .flat_map(|path| {
                        let orig = self.entry(path).and_then(|entry| entry.orig_path.clone());
                        std::iter::once(path.clone()).chain(orig)
                    })
                    .collect(),
            ),
        };
        self.write(Write::Unstage(write::Unstage { paths }), Expect::default())
    }

    /// 要丢弃这几个文件在工作区里的改动：先确认。有冲突的丢弃不了，不在里面；一个都没有是 None。
    pub fn discard_plan(&self, paths: &[String]) -> Option<DiscardPlan> {
        let entries: Vec<&Entry> = (paths.iter())
            .filter_map(|path| self.entry(path))
            .filter(|entry| entry.unstaged.is_some() && entry.unstaged != Some(Kind::Conflicted))
            .collect();
        if entries.is_empty() {
            return None;
        }
        let (untracked, tracked): (Vec<&Entry>, Vec<&Entry>) =
            (entries.iter()).partition(|entry| entry.unstaged == Some(Kind::Untracked));
        let paths = |list: &[&Entry]| list.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
        let (title, body, done) = match entries.as_slice() {
            // 句子同电脑版（fr-git 的 changes.rs `discard_file`）
            [one] if one.unstaged == Some(Kind::Untracked) => (
                tr("丢弃改动？").to_string(),
                fr_core::tf!(
                    "未跟踪文件 {path} 将被删除。可在通知中撤销。",
                    path = one.path
                ),
                fr_core::tf!("已丢弃 {file} 的改动", file = one.path),
            ),
            [one] => (
                tr("丢弃改动？").to_string(),
                fr_core::tf!(
                    "将丢弃 {path} 的未暂存改动。可在通知中撤销。",
                    path = one.path
                ),
                fr_core::tf!("已丢弃 {file} 的改动", file = one.path),
            ),
            _ => (
                fr_core::tf!("丢弃 {entries} 个文件的改动？", entries = entries.len()),
                fr_core::tf!(
                    "将丢弃 {entries} 个文件的未暂存改动，并删除其中 {untracked} 个未跟踪文件。可在通知中撤销。\n\n{entries2}",
                    entries = entries.len(),
                    untracked = untracked.len(),
                    entries2 = name_list(&entries)
                ),
                fr_core::tf!("已丢弃 {count} 个文件的改动", count = entries.len()),
            ),
        };
        let (tracked, untracked) = (paths(&tracked), paths(&untracked));
        let fingerprint = write::FingerprintAsk {
            repo: self.path.clone(),
            tracked: tracked.clone(),
            untracked: untracked.clone(),
        };
        Some(DiscardPlan {
            title,
            body,
            done,
            fingerprint: Call {
                method: "repo.fingerprint",
                params: serde_json::to_value(fingerprint).unwrap_or_default(),
            },
            tracked,
            untracked,
        })
    }

    /// 确认以后真的丢弃：`token` 是确认框打开时 `repo.fingerprint` 回的，这些文件之后又被改了就不做。
    pub fn discard(&self, plan: &DiscardAsk) -> Result<Call> {
        let expect = Expect {
            content: Some(write::Content {
                tracked: plan.tracked.clone(),
                untracked: plan.untracked.clone(),
                token: plan.token.clone(),
            }),
            ..Default::default()
        };
        let discard = Write::Discard(write::Discard {
            tracked: plan.tracked.clone(),
            untracked: plan.untracked.clone(),
        });
        self.write(discard, expect)
    }

    /// 撤销一次丢弃（结果的 `data.overwritten` 原样交回来）。
    pub fn undo_overwrite(&self, record: Value) -> Result<Call> {
        let record: write::Overwritten = serde_json::from_value(record)?;
        let undo = Write::UndoOverwrite(write::UndoOverwrite { record });
        self.write(undo, Expect::default())
    }

    /// 把 `path` 加进 `.gitignore`。
    pub fn ignore(&self, path: &str) -> Result<Call> {
        let ignore = Write::IgnoreAdd(write::IgnoreAdd { path: path.into() });
        self.write(ignore, Expect::default())
    }

    /// 提交暂存区。提交的是现在列着的这一份：在别处又暂存、取消暂存了就不提交（写前核对）。
    /// 说明空着、没有暂存的改动（不是修改上次提交时）是错误，原话给人看。
    pub fn commit(&self, message: &str, amend: bool, no_verify: bool) -> Result<Call> {
        let message = message.trim();
        if message.is_empty() {
            bail!(tr("请先填写提交说明"));
        }
        let status = &self.snap.status;
        if !amend && status.staged().next().is_none() {
            bail!(tr("没有已暂存的改动"));
        }
        let expect = Expect {
            staged: Some(write::staged_digest(
                status.head.as_deref(),
                status.entries.iter(),
            )),
            ..Default::default()
        };
        let commit = Write::Commit(write::Commit {
            message: message.to_string(),
            amend,
            no_verify,
        });
        self.write(commit, expect)
    }

    /// 任意一个写：`method` 是写的方法，`params` 是它自己的字段（不带 `repo`、`expect`），`expect` 是
    /// 写前核对。参数不合这个方法的结构是错误。
    pub fn write_call(&self, method: &str, params: Value, expect: Expect) -> Result<Call> {
        let mut full = params;
        if let Value::Object(map) = &mut full {
            map.insert("repo".into(), Value::String(self.path.clone()));
        }
        let Some(ask) = WriteAsk::parse(method, full, Vec::new()) else {
            bail!("not a write: {method}");
        };
        self.write(ask?.write, expect)
    }

    /// 界面给的写前核对：空的是不核对，`head` 是「HEAD 还是现在这样」，别的是 [`Expect`] 的 JSON
    /// （其中 `head` 写成 `true` 的换成现在的 HEAD）。
    pub fn expect_from(&self, text: &str) -> Result<Expect> {
        match text {
            "" => Ok(Expect::default()),
            "head" => Ok(self.head_expect()),
            _ => {
                let mut value: Value = serde_json::from_str(text)?;
                let with_head = value.get("head") == Some(&Value::Bool(true));
                // 暂存的内容还是现在这样（并入之前的提交：确认框开着时又暂存了别的就不做）
                let with_staged = value.get("staged") == Some(&Value::Bool(true));
                if let Value::Object(map) = &mut value {
                    if with_head {
                        map.remove("head");
                    }
                    if with_staged {
                        map.remove("staged");
                    }
                }
                let mut expect: Expect = serde_json::from_value(value)?;
                if with_head {
                    expect.head = self.head_expect().head;
                }
                if with_staged {
                    let head = self.snap.head.head.as_deref();
                    expect.staged = Some(fr_core::write::staged_digest(
                        head,
                        self.snap.status.entries.iter(),
                    ));
                }
                Ok(expect)
            }
        }
    }
}

/// [`RepoState::stage`] 的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Staging {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<Call>,
    /// 跳过的冲突文件
    pub skipped: usize,
}

/// 丢弃之前要问的话，和确认框打开时要先调的 `repo.fingerprint`。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiscardPlan {
    pub title: String,
    pub body: String,
    /// 做完以后说的
    pub done: String,
    pub fingerprint: Call,
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
}

/// 确认以后交回来的。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiscardAsk {
    #[serde(default)]
    pub tracked: Vec<String>,
    #[serde(default)]
    pub untracked: Vec<String>,
    pub token: String,
}

/// 这个文件在这一栏里算哪种改动；不在这一栏是 None。
fn kind_in(entry: &Entry, area: Area) -> Option<Kind> {
    match area {
        Area::Unstaged => entry.unstaged,
        Area::Staged => entry.staged,
    }
}

fn file_row(entry: &Entry, area: Area) -> FileRow {
    let kind = kind_in(entry, area).unwrap_or(Kind::Modified);
    let (dir, name) = match entry.path.trim_end_matches('/').rsplit_once('/') {
        Some((dir, name)) => (dir.to_string(), name.to_string()),
        None => (String::new(), entry.path.trim_end_matches('/').to_string()),
    };
    FileRow {
        path: entry.path.clone(),
        // 改名前的路径只跟着已暂存的那一栏
        old_path: match area {
            Area::Staged => entry.orig_path.clone(),
            Area::Unstaged => None,
        },
        name,
        dir,
        kind,
        letter: kind.letter(),
        submodule: entry.submodule,
        partial: entry.staged.is_some() && entry.unstaged.is_some(),
    }
}

/// 确认框里列的文件名：最多 8 个，再多写「等 N 个」。
fn name_list(entries: &[&Entry]) -> String {
    const SHOWN: usize = 8;
    let mut text = (entries.iter().take(SHOWN))
        .map(|entry| entry.path.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if entries.len() > SHOWN {
        text.push('\n');
        text.push_str(&fr_core::tf!("等 {count} 个文件", count = entries.len()));
    }
    text
}

/// 分支按 `/` 拆成树（见 [`grow`]）。
fn tree<'a>(items: impl Iterator<Item = (&'a str, &'a Branch)>) -> Vec<Node> {
    grow(
        items
            .map(|(path, branch)| {
                let leaf = Node {
                    name: String::new(),
                    full: branch.name.clone(),
                    children: Vec::new(),
                    branch: Some(branch.clone()),
                    tag: None,
                    count: 0,
                };
                (path, leaf)
            })
            .collect(),
    )
}

impl Node {
    fn folder(&self) -> bool {
        self.branch.is_none() && self.tag.is_none()
    }
}

/// 按 `/` 拆成树，叶子是给的节点（名字换成最后一段）。排法同电脑版 `sidebar.rs` 的 `tree_rows`：
/// 同一层里目录在前、按名字排，叶子在后、不分大小写按名字排。
fn grow(items: Vec<(&str, Node)>) -> Vec<Node> {
    let mut roots: Vec<Node> = Vec::new();
    for (path, mut leaf) in items {
        let mut level = &mut roots;
        let mut prefix = String::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                leaf.name = part.to_string();
                level.push(leaf);
                break;
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let at = match level
                .iter()
                .position(|node| node.folder() && node.name == part)
            {
                Some(at) => at,
                None => {
                    level.push(Node {
                        name: part.to_string(),
                        full: prefix.clone(),
                        children: Vec::new(),
                        branch: None,
                        tag: None,
                        count: 0,
                    });
                    level.len() - 1
                }
            };
            level[at].count += 1;
            level = &mut level[at].children;
        }
    }
    sort_tree(&mut roots);
    roots
}

fn sort_tree(level: &mut [Node]) {
    for node in level.iter_mut() {
        sort_tree(&mut node.children);
    }
    level.sort_by(|a, b| match (a.folder(), b.folder()) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (true, true) => a.name.cmp(&b.name),
        (false, false) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
}

/// 贮藏列表里写的，去掉 git 加的前缀（同电脑版）：`On main: 说明` → `说明`，
/// `WIP on main: abc 说明` → `abc 说明`。
pub(crate) fn stash_title(message: &str) -> String {
    match message.split_once(": ") {
        Some((prefix, rest)) if prefix.starts_with("On ") || prefix.starts_with("WIP on ") => {
            rest.to_string()
        }
        _ => message.to_string(),
    }
}

/// 路径的最后一段。
fn leaf(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

fn same_dir(a: &str, b: &str) -> bool {
    let norm = |path: &str| path.trim_end_matches(['/', '\\']).replace('\\', "/");
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::events::Topic;

    fn entry(path: &str, staged: Option<Kind>, unstaged: Option<Kind>) -> Value {
        json!({"kind": "file", "id": path, "data": {"path": path, "staged": staged, "unstaged": unstaged}})
    }

    fn branch(kind: &str, name: &str, current: bool) -> Value {
        json!({"kind": kind, "id": name, "data": {"name": name, "target": "a1", "current": current}})
    }

    fn repo(items: Vec<Value>) -> RepoState {
        let mut repo = RepoState::new("/src/mochi");
        let event: Event = serde_json::from_value(json!({
            "topic": "repo", "rev": 1, "snapshot": items,
        }))
        .unwrap();
        assert_eq!(event.topic, Topic::Repo);
        repo.apply(event).unwrap();
        repo
    }

    fn sample() -> RepoState {
        repo(vec![
            json!({"kind": "head", "id": "", "data": {
                "branch": "feat/home", "head": "9f3c2a1e0b5d", "upstream": "origin/feat/home", "ahead": 1,
                "counts": {"staged": 2, "unstaged": 2, "untracked": 1, "conflicted": 1}, "changes": 5,
            }}),
            entry(
                "src/pages/Home.tsx",
                Some(Kind::Modified),
                Some(Kind::Modified),
            ),
            entry("docs/notes.md", None, Some(Kind::Untracked)),
            entry("src/login.ts", None, Some(Kind::Conflicted)),
            json!({"kind": "file", "id": "src/new.css", "data": {
                "path": "src/new.css", "orig_path": "src/old.css", "staged": "renamed",
            }}),
            branch("branch", "feat/home", true),
            branch("branch", "feat/search", false),
            branch("branch", "main", false),
            branch("remote_branch", "origin/main", false),
            branch("remote_branch", "origin/feat/home", false),
            branch("remote_branch", "team/a/dev", false),
            json!({"kind": "remote", "id": "origin", "data": {"url": "git@example.com:x/mochi.git", "head": "main"}}),
            json!({"kind": "remote", "id": "team/a", "data": {}}),
            json!({"kind": "tag", "id": "v1.0", "data": {"name": "v1.0", "target": "a1"}}),
            json!({"kind": "stash", "id": "stash@{0}", "data": {
                "selector": "stash@{0}", "target": "b2", "time": 1, "message": "On main: 另一种排法",
            }}),
            json!({"kind": "stash", "id": "stash@{1}", "data": {
                "selector": "stash@{1}", "target": "b3", "time": 1, "message": "WIP on main: 1234abc 说明",
            }}),
        ])
    }

    #[test]
    fn 头部写分支名或提交号() {
        let head = sample().head();
        assert!(head.ready && !head.detached);
        assert_eq!(head.label, "feat/home");
        let detached = repo(vec![
            json!({"kind": "head", "id": "", "data": {"head": "9f3c2a1e0b5d"}}),
        ]);
        assert_eq!(detached.head().label, "9f3c2a1");
        assert!(detached.head().detached);
        assert!(!RepoState::new("/x").head().ready);
        // 顶栏按钮的字同电脑版
        assert_eq!(head.button, "feat/home");
        assert_eq!(detached.head().button, "分离的 HEAD（9f3c2a1e）");
        assert_eq!(RepoState::new("/x").head().button, "…");
    }

    #[test]
    fn 停在一半的横幅() {
        let head = |data: Value| json!({"kind": "head", "id": "", "data": data});
        assert_eq!(sample().banner(), None);
        // 合并有冲突：不能提交，也没有「跳过」
        let merge = repo(vec![
            head(json!({"branch": "main", "head": "a1", "op": "merge"})),
            entry("a.txt", None, Some(Kind::Conflicted)),
        ])
        .banner()
        .unwrap();
        assert_eq!(
            merge.text,
            "合并已暂停：1 个文件有冲突。请在「本地修改」中解决后点击「提交合并」。"
        );
        assert!(!merge.can_go && !merge.can_skip);
        assert_eq!((merge.go.as_str(), merge.conflicts), ("提交合并", 1));
        // 解决完了
        let merged = repo(vec![
            head(json!({"branch": "main", "head": "a1", "op": "merge"})),
            entry("a.txt", Some(Kind::Modified), None),
        ])
        .banner()
        .unwrap();
        assert!(merged.can_go);
        // 变基：冲突解决完能继续、能跳过；带着停在哪个提交和第几步
        let paused = json!({"stopped": "0123456789abcdef", "step": [2, 5], "head": "b2"});
        let rebase = repo(vec![
            head(json!({"head": "b2", "op": "rebase", "rebase": paused})),
            entry("a.txt", Some(Kind::Modified), None),
        ])
        .banner()
        .unwrap();
        assert_eq!(rebase.text, "变基已暂停：冲突已全部解决。");
        assert!(rebase.can_go && rebase.can_skip);
        assert_eq!(rebase.at.as_deref(), Some("0123456789abcdef"));
        assert_eq!(rebase.step.as_deref(), Some("步骤 2/5"));
        // 没有暂存的改动：内容已经有了，只能跳过
        let empty = repo(vec![head(json!({"head": "b2", "op": "cherry_pick"}))])
            .banner()
            .unwrap();
        assert_eq!(empty.text, "挑拣已暂停：提交内容已存在。");
        assert!(!empty.can_go && empty.can_skip);
        // 停下修改：没有 `op`，只有 `rebase`；「整理提交」起的叫整理，有没暂存的改动不能继续
        let edit = json!({
            "stopped": "0123456789abcdef", "amend": "0123456789abcdef", "head": "c3", "curating": true,
        });
        let edit = repo(vec![
            head(json!({"head": "c3", "rebase": edit})),
            entry("a.txt", None, Some(Kind::Modified)),
        ])
        .banner()
        .unwrap();
        assert_eq!(edit.op, InProgress::Rebase);
        assert_eq!(
            edit.text,
            "整理已暂停于 01234567。暂存改动后点击「继续」，即可并入该提交。"
        );
        assert_eq!(
            edit.more.as_deref(),
            Some("1 个文件有未暂存改动。请暂存或丢弃。")
        );
        assert!(!edit.can_go && !edit.can_skip);
    }

    #[test]
    fn 改动分两栏() {
        let repo = sample();
        let view = repo.changes("");
        let names = |rows: &[FileRow]| rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&view.unstaged), ["Home.tsx", "notes.md", "login.ts"]);
        assert_eq!(names(&view.staged), ["Home.tsx", "new.css"]);
        assert_eq!(view.unstaged[0].dir, "src/pages");
        assert!(view.unstaged[0].partial && view.staged[0].partial);
        assert_eq!(view.unstaged[1].letter, "?");
        assert_eq!(view.unstaged[2].letter, "U");
        assert_eq!(view.staged[1].old_path.as_deref(), Some("src/old.css"));
        assert_eq!(view.conflicted, 1);
        // 过滤不分大小写，总数还是过滤前的
        let filtered = repo.changes("HOME");
        assert_eq!(names(&filtered.unstaged), ["Home.tsx"]);
        assert_eq!((filtered.unstaged_total, filtered.staged_total), (3, 2));
    }

    #[test]
    fn 分支拆成树() {
        let view = sample().refs("");
        assert_eq!(view.branches.len(), 2);
        let feat = &view.branches[0];
        assert_eq!(
            (feat.name.as_str(), feat.full.as_str(), feat.count),
            ("feat", "feat", 2)
        );
        assert_eq!(feat.children[0].full, "feat/home");
        assert!(feat.children[0].branch.as_ref().unwrap().current);
        assert_eq!(view.branches[1].name, "main");
        // 远程名带 `/` 的照名单认
        let remotes: Vec<(&str, usize)> = (view.remotes.iter())
            .map(|r| (r.name.as_str(), r.children.len()))
            .collect();
        assert_eq!(remotes, [("origin", 2), ("team/a", 1)]);
        assert_eq!(view.remotes[1].children[0].full, "team/a/dev");
        assert_eq!(view.remotes[0].head.as_deref(), Some("main"));
        assert_eq!(view.stashes[0].title, "另一种排法");
        assert_eq!(view.stashes[1].title, "1234abc 说明");
        // 同一层目录在前、叶子在后
        assert_eq!(view.remotes[0].children[0].name, "feat");
        assert_eq!(view.remotes[0].children[1].name, "main");
        assert_eq!((view.remote_count, view.remotes[0].count), (3, 2));
        assert!(view.remotes[0].configured);
        assert_eq!(view.tag_tree[0].tag.as_ref().unwrap().name, "v1.0");
        assert_eq!(view.branch_names, ["feat/home", "feat/search", "main"]);
        // 过滤：没有匹配的远程不列；数的是匹配的
        let only = sample().refs("search");
        assert_eq!(only.branches[0].children.len(), 1);
        assert!(only.remotes.is_empty() && only.tags.is_empty());
        assert_eq!((only.branch_total, only.branch_count), (3, 1));
        assert_eq!(only.branch_names.len(), 3);
        // 贮藏按列出来的说明过滤（不认 git 加的前缀）
        assert_eq!(sample().refs("另一种").stashes.len(), 1);
        assert!(sample().refs("On main").stashes.is_empty());
    }

    #[test]
    fn 暂存跳过冲突的() {
        let repo = sample();
        // 空的什么都不做（过滤后没有匹配的不能变成全部）
        assert!(repo.stage(&[]).unwrap().call.is_none());
        // 全部暂存：有冲突时按清单列、冲突的跳过；藏着未跟踪的也不暂存
        let all = repo.stage_all(false).unwrap();
        assert_eq!(all.skipped, 1);
        assert_eq!(
            all.call.unwrap().params["paths"],
            json!(["src/pages/Home.tsx", "docs/notes.md"])
        );
        let tracked = repo.stage_all(true).unwrap();
        assert_eq!(
            tracked.call.unwrap().params["paths"],
            json!(["src/pages/Home.tsx"])
        );
        let some = repo
            .stage(&["src/login.ts".into(), "docs/notes.md".into()])
            .unwrap();
        assert_eq!(some.skipped, 1);
        assert_eq!(some.call.unwrap().params["paths"], json!(["docs/notes.md"]));
        // 只点一个冲突的：标记为已解决
        let one = repo.stage(&["src/login.ts".into()]).unwrap();
        assert_eq!((one.skipped, one.call.is_some()), (0, true));
    }

    #[test]
    fn 取消暂存带上改名前的路径() {
        let call = sample().unstage(&["src/new.css".into()]).unwrap();
        assert_eq!(call.method, "repo.index.unstage");
        assert_eq!(call.params["paths"], json!(["src/new.css", "src/old.css"]));
    }

    #[test]
    fn 丢弃先问再核对内容() {
        let repo = sample();
        let plan = repo
            .discard_plan(&[
                "src/pages/Home.tsx".into(),
                "docs/notes.md".into(),
                "src/login.ts".into(),
            ])
            .unwrap();
        assert_eq!(plan.tracked, ["src/pages/Home.tsx"]);
        assert_eq!(plan.untracked, ["docs/notes.md"]);
        assert_eq!(plan.fingerprint.method, "repo.fingerprint");
        let call = repo
            .discard(&DiscardAsk {
                tracked: plan.tracked,
                untracked: plan.untracked,
                token: "t1".into(),
            })
            .unwrap();
        assert_eq!(call.method, "repo.index.discard");
        assert_eq!(call.params["expect"]["content"]["token"], "t1");
        // 只有冲突的：没有可丢弃的
        assert!(repo.discard_plan(&["src/login.ts".into()]).is_none());
    }

    #[test]
    fn 提交核对暂存区() {
        let repo = sample();
        assert!(repo.commit("  ", false, false).is_err());
        let call = repo.commit(" 首页改成单列\n", false, false).unwrap();
        assert_eq!(call.method, "repo.commit.create");
        assert_eq!(call.params["message"], "首页改成单列");
        assert!(call.params["expect"]["staged"].is_string());
        let empty = super::tests::repo(vec![entry("a", None, Some(Kind::Modified))]);
        assert!(empty.commit("x", false, false).is_err());
        assert!(empty.commit("x", true, false).is_ok());
    }

    #[test]
    fn 读改动的参数() {
        let repo = sample();
        let untracked = repo
            .diff_ask(Area::Unstaged, "docs/notes.md", None)
            .unwrap();
        assert_eq!(
            (untracked.from, untracked.to),
            (Some(End::Empty), End::Worktree)
        );
        let renamed = repo.diff_ask(Area::Staged, "src/new.css", Some(8)).unwrap();
        assert_eq!(renamed.paths, ["src/new.css", "src/old.css"]);
        assert_eq!((renamed.to, renamed.context), (End::Index, Some(8)));
        assert!(repo.diff_ask(Area::Staged, "nope", None).is_err());
    }

    #[test]
    fn 别的写照结构核对() {
        let repo = sample();
        let head = repo.expect_from("head").unwrap();
        let call = repo
            .write_call("repo.branch.checkout", json!({"target": "main"}), head)
            .unwrap();
        assert_eq!(
            call.params["expect"]["head"]["branch"],
            "refs/heads/feat/home"
        );
        assert_eq!(call.params["target"], "main");
        let none = Expect::default();
        assert!(
            repo.write_call("repo.diff", json!({}), none.clone())
                .is_err()
        );
        assert!(
            repo.write_call("repo.branch.checkout", json!({}), none)
                .is_err()
        );
        // 核对里的 head 写成 true：换成现在的 HEAD，别的照给的
        let mixed = repo
            .expect_from(
                r#"{"head": true, "revs": [{"rev": "stash@{0}", "id": "b2"}], "idle": true}"#,
            )
            .unwrap();
        assert_eq!(mixed.head.unwrap().id.as_deref(), Some("9f3c2a1e0b5d"));
        assert_eq!(mixed.revs[0].rev, "stash@{0}");
        assert!(mixed.idle && repo.expect_from("").unwrap().is_empty());
    }
}
