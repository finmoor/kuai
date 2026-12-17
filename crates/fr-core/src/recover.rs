//! 找回提交（电脑版的 fr-git `repo/recover.rs`、网页共用）：HEAD 和各本地分支的记录（reflog）合成一步步的
//! 操作，认出是什么操作、要找回的是哪个提交，写给人看的句子。
//!
//! - HEAD 和某个分支上同一时刻、同一提交、同一句话的两条合成一条：分支那条说明动的是哪个分支、动之前在哪。
//!   变基中间的每一步（start、pick）在分支上的不列。
//! - 来自哪：前端自己执行的命令（开始、结束的时间）对得上的算 Kuai，其余算终端；记录开始之前的不知道。
//! - 删掉的分支：git 删分支会连它的 reflog 一起删，前端删分支时自己记下指向哪（[`deleted_step`]）。
//! - 零散的提交：`repo.dangling` 给的（[`to_loose_steps`]）。

use crate::i18n::tr;
use crate::refs::branch_name_from;
use crate::stash::stash_label;
use crate::tf;

/// 加粗的那段（分支名）在句子里的位置：翻译好的句子按它拆开
pub const MARK: &str = "\u{1}";

/// 这一步做了什么。
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Commit,
    Amend,
    Merge,
    CherryPick,
    Revert,
    Reset,
    Rebase,
    Checkout,
    Pull,
    Fetch,
    NewBranch,
    Rename,
    /// 在 Kuai 里删掉的分支（Kuai 自己记的）
    Deleted,
    /// 零散的提交：没有任何记录指向它
    Loose,
    /// 零散的提交里认出来的丢弃的贮藏
    Stash,
    Other,
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Commit => tr("提交"),
            Op::Amend => tr("修改提交"),
            Op::Merge => tr("合并"),
            Op::CherryPick => tr("挑拣"),
            Op::Revert => tr("还原"),
            Op::Reset => tr("重置"),
            Op::Rebase => tr("变基"),
            Op::Checkout => tr("切换"),
            Op::Pull => tr("拉取"),
            Op::Fetch => tr("获取"),
            Op::NewBranch => tr("新建分支"),
            Op::Rename => tr("重命名"),
            Op::Deleted => tr("删除分支"),
            Op::Loose => tr("零散的提交"),
            Op::Stash => tr("丢弃的贮藏"),
            Op::Other => tr("其他"),
        }
    }
}

/// 这一步是谁做的。
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Kuai,
    Terminal,
    /// 活动记录开始之前的，不知道
    Unknown,
}

/// reflog 里的一条（还没合并）。
pub type Raw = crate::repo::ReflogEntry;

/// 列表里的一步。
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// Unix 秒：reflog 记下它的时间；零散的提交是提交的时间
    pub at: i64,
    pub op: Op,
    /// 动的是哪个分支；只动了 HEAD 的（分离的 HEAD、切换）是 None
    pub branch: Option<String>,
    pub id: String,
    pub subject: String,
    /// 动之前在哪：提交号和它的说明
    pub old: Option<(String, String)>,
    /// reflog 里的那句话
    pub message: String,
    /// 分支上那句话和 HEAD 上的不一样时（变基完成）
    pub branch_message: Option<String>,
    /// 要找回的那个提交不在任何分支、远程分支、标签上
    pub off: bool,
    /// 提交已经被 git 清理了（删掉的分支记得太久）
    pub gone: bool,
    pub from: Source,
}

impl Step {
    /// 找回时要的是动之前的位置（重置前、修改前、变基前、离开分离的 HEAD 前）。
    pub fn before(&self) -> Option<&(String, String)> {
        let wanted = match self.op {
            Op::Reset | Op::Amend => true,
            Op::Rebase | Op::Pull => self.message.contains("finish"),
            Op::Checkout => checkout_ends(&self.message).is_some_and(|(from, _)| is_hash(from)),
            _ => false,
        };
        self.old.as_ref().filter(|_| wanted)
    }

    /// 要找回的提交。
    pub fn target(&self) -> &str {
        self.before().map_or(&self.id, |(id, _)| id)
    }

    pub fn target_subject(&self) -> &str {
        self.before().map_or(&self.subject, |(_, subject)| subject)
    }

    /// 动的是哪个分支（给人看）：没记分支的变基完成、放弃从那句话里取
    pub fn branch_label(&self) -> String {
        if let Some(branch) = &self.branch {
            return branch.clone();
        }
        match self.message.split_once("returning to ") {
            Some((_, to)) => short_name(to.trim()),
            None => "HEAD".into(),
        }
    }

    /// 新建分支时默认的名字（可能和已有的重名，用的时候再挑一个没占用的）。
    pub fn default_name(&self) -> String {
        let base = self
            .branch
            .clone()
            .unwrap_or_else(|| "head".into())
            .replace('/', "-");
        match (self.op, self.before()) {
            (Op::Deleted, _) => self.branch.clone().unwrap_or_default(),
            (Op::Stash, _) => branch_name_from(&stash_label(&self.subject), &self.id),
            (Op::Reset, Some(_)) => format!("{base}-before-reset"),
            (Op::Amend, Some(_)) => format!("{base}-before-amend"),
            (Op::Rebase | Op::Pull, Some(_)) => format!("{base}-before-rebase"),
            _ => branch_name_from(self.target_subject(), self.target()),
        }
    }

    /// 「内容」一栏：一句话，和其中加粗的那段（分支名）。句子里加粗的位置是 [`MARK`]。
    pub fn content(&self) -> (String, Option<String>) {
        let new = short(&self.id);
        let branch = self.branch_label();
        let ff = self.message.to_ascii_lowercase().ends_with("fast-forward");
        match self.op {
            Op::Reset => match &self.old {
                Some((old, _)) => (
                    tf!(
                        "{branch}：{old} → {new}",
                        branch = MARK,
                        old = short(old),
                        new
                    ),
                    Some(branch),
                ),
                None => (tf!("{branch} → {new}", branch = MARK, new), Some(branch)),
            },
            Op::Checkout => match checkout_ends(&self.message) {
                Some((from, to)) => (
                    tf!("{from} → {to}", from = short_name(from), to = MARK),
                    Some(short_name(to)),
                ),
                None => (self.message.clone(), None),
            },
            Op::Merge | Op::Pull | Op::Fetch if ff || self.op == Op::Fetch => (
                tf!("{branch} 快进到 {new}", branch = MARK, new),
                Some(branch),
            ),
            Op::Rebase | Op::Pull if self.message.contains("abort") => {
                (tf!("中止变基 → {branch}", branch = MARK), Some(branch))
            }
            Op::Rebase | Op::Pull if self.message.contains("finish") => {
                match self.branch_message.as_deref().and_then(onto) {
                    Some(onto) => (
                        tf!("{branch} 变基到 {onto}", branch = MARK, onto = short(onto)),
                        Some(branch),
                    ),
                    None => (
                        tf!("{branch} 已变基 · {new}", branch = MARK, new),
                        Some(branch),
                    ),
                }
            }
            Op::NewBranch => (tf!("{branch} → {new}", branch = MARK, new), Some(branch)),
            Op::Rename => match rename_from(&self.message) {
                Some(from) => (
                    tf!("{old} → {branch}", old = from, branch = MARK),
                    Some(branch),
                ),
                None => (self.message.clone(), None),
            },
            Op::Deleted => (
                tf!("{branch}（{id}）", branch = MARK, id = new),
                Some(branch),
            ),
            Op::Stash => (stash_label(&self.subject), None),
            Op::Other => (self.message.clone(), None),
            _ => (self.subject.clone(), None),
        }
    }

    /// 选中时横幅上的说明。
    /// `time` 是这一步的时间（给人看的写法，各端自己写）。
    pub fn explain(&self, time: &str) -> String {
        if self.gone {
            return tr("提交已被 Git 清理，无法找回。").into();
        }
        match self.op {
            Op::Loose => return tr("无记录指向此提交，Git 约两周后将清理。").into(),
            Op::Stash => {
                return tr("贮藏已丢弃且无记录指向，Git 约两周后将清理。").into();
            }
            _ => {}
        }
        let state = match self.off {
            true => tr("已不在任何分支上"),
            false => tr("还在分支上"),
        };
        let branch = self.branch_label();
        let mut text = match (self.op, self.before()) {
            (Op::Reset, Some((old, _))) => tf!(
                "{branch} 重置至 {new} · {time}。原提交 {old} {state}。",
                time,
                branch,
                old = short(old),
                new = short(&self.id),
                state
            ),
            (Op::Amend, Some((old, _))) => tf!(
                "修改提交 · {time}。原提交 {old} {state}。",
                time,
                old = short(old),
                state
            ),
            (Op::Rebase | Op::Pull, Some((old, _))) => tf!(
                "{branch} 变基后位于 {new} · {time}。原提交 {old} {state}。",
                time,
                branch,
                new = short(&self.id),
                old = short(old),
                state
            ),
            (Op::Checkout, Some((old, _))) => tf!(
                "离开分离的 HEAD · {time}。原提交 {old} {state}。",
                time,
                old = short(old),
                state
            ),
            (Op::Deleted, _) => tf!(
                "在 Kuai 中删除分支 {branch} · {time}。原提交 {id} {state}。",
                time,
                branch,
                id = short(&self.id),
                state
            ),
            _ => tf!("{id} {state}。", id = short(&self.id), state),
        };
        if self.off {
            text.push_str(tr("不在分支上的提交记录保留 30 天。"));
        }
        text
    }

    /// 找回的按钮上写什么。
    pub fn action_label(&self) -> &'static str {
        match (self.op, self.before().is_some()) {
            (Op::Reset, true) => tr("从重置前的位置新建分支…"),
            (Op::Amend, true) => tr("从修改前的提交新建分支…"),
            (Op::Rebase | Op::Pull, true) => tr("从变基前的位置新建分支…"),
            (Op::Deleted, _) => tr("按原名恢复分支…"),
            _ => tr("从这里新建分支…"),
        }
    }

    pub fn matches(&self, needle: &str) -> bool {
        needle.is_empty()
            || self.id.starts_with(needle)
            || self
                .old
                .as_ref()
                .is_some_and(|(id, _)| id.starts_with(needle))
            || self.subject.to_lowercase().contains(needle)
            || self.message.to_lowercase().contains(needle)
            || self
                .branch
                .as_ref()
                .is_some_and(|branch| branch.to_lowercase().contains(needle))
    }
}

/// 两句 reflog 的话说的是同一件事：一样，或者都是变基、拉取时变基（HEAD 上写「returning to」，
/// 分支上写「onto」）。
fn same_kind(a: &str, b: &str) -> bool {
    a == b
        || (a.starts_with("rebase") && b.starts_with("rebase"))
        || (a.starts_with("pull") && b.starts_with("pull"))
}

/// HEAD 和各分支的记录合成一列，新的在前。分支上的一条在 HEAD 上有同一时刻、同一提交、同一件事的
/// 那条，就并进去：记下动的是哪个分支、分支动之前在哪。
pub fn merge(raws: Vec<Raw>) -> Vec<Step> {
    let mut refs: Vec<(String, Vec<Raw>)> = Vec::new();
    for raw in raws {
        match refs.iter_mut().find(|(name, _)| *name == raw.reference) {
            Some((_, list)) => list.push(raw),
            None => refs.push((raw.reference.clone(), vec![raw])),
        }
    }
    let old_of = |list: &[Raw], ix: usize| {
        list.get(ix + 1)
            .map(|raw| (raw.id.clone(), raw.subject.clone()))
    };
    let new_step = |raw: &Raw, branch: Option<String>, old| Step {
        at: raw.time,
        op: classify(&raw.action),
        branch,
        id: raw.id.clone(),
        subject: raw.subject.clone(),
        old,
        message: raw.action.clone(),
        branch_message: None,
        off: false,
        gone: false,
        from: Source::Unknown,
    };
    let head = refs
        .iter()
        .position(|(name, _)| name == "HEAD")
        .map(|ix| refs.remove(ix).1)
        .unwrap_or_default();
    let mut head_steps: Vec<Step> = head
        .iter()
        .enumerate()
        .map(|(ix, raw)| new_step(raw, None, old_of(&head, ix)))
        .collect();
    let mut steps = Vec::new();
    for (name, list) in &refs {
        for (ix, raw) in list.iter().enumerate() {
            let old = old_of(list, ix);
            let twin = head_steps.iter_mut().find(|step| {
                step.branch.is_none()
                    && step.at == raw.time
                    && step.id == raw.id
                    && same_kind(&step.message, &raw.action)
            });
            match twin {
                Some(step) => {
                    step.branch = Some(name.clone());
                    if old.is_some() {
                        step.old = old;
                    }
                    if step.message != raw.action {
                        step.branch_message = Some(raw.action.clone());
                    }
                }
                None => steps.push(new_step(raw, Some(name.clone()), old)),
            }
        }
    }
    // HEAD 的在前：同一秒里先列它（排序是稳定的）
    head_steps.extend(steps);
    head_steps.sort_by_key(|step| std::cmp::Reverse(step.at));
    head_steps
}

/// reflog 那句话的开头（冒号前）认出是什么操作。
pub fn classify(message: &str) -> Op {
    let (kind, rest) = message.split_once(':').unwrap_or((message, ""));
    let (kind, rest) = (kind.trim(), rest.trim());
    match kind {
        "commit" | "commit (initial)" | "am" => Op::Commit,
        "commit (amend)" => Op::Amend,
        "commit (merge)" => Op::Merge,
        "reset" => Op::Reset,
        "checkout" | "switch" => Op::Checkout,
        _ if kind.eq_ignore_ascii_case("branch") => {
            if rest.starts_with("Created from") {
                Op::NewBranch
            } else if rest.starts_with("renamed") {
                Op::Rename
            } else if rest.starts_with("Reset to") {
                Op::Reset
            } else {
                Op::Other
            }
        }
        _ if kind.starts_with("rebase") => Op::Rebase,
        _ if kind.starts_with("pull") => Op::Pull,
        _ if kind.starts_with("merge") => Op::Merge,
        _ if kind.starts_with("cherry-pick") => Op::CherryPick,
        _ if kind.starts_with("revert") => Op::Revert,
        _ if kind.starts_with("fetch") => Op::Fetch,
        _ => Op::Other,
    }
}

/// 变基（含拉取时变基）中间的一步：开始、挑拣、继续……不是完成、放弃。
pub fn intermediate(message: &str) -> bool {
    let kind = message.split_once(':').map_or(message, |(kind, _)| kind);
    let rebasing =
        kind.starts_with("rebase") || (kind.starts_with("pull") && kind.contains("rebase"));
    rebasing && !kind.contains("finish") && !kind.contains("abort")
}

/// `checkout: moving from A to B` 里的 A、B。
pub fn checkout_ends(message: &str) -> Option<(&str, &str)> {
    let rest = message.split_once("moving from ")?.1;
    let (from, to) = rest.rsplit_once(" to ")?;
    Some((from.trim(), to.trim()))
}

/// `rebase (finish): refs/heads/x onto <提交>` 里的提交。
pub fn onto(message: &str) -> Option<&str> {
    let onto = message.rsplit_once(" onto ")?.1.trim();
    (!onto.is_empty()).then_some(onto)
}

/// `Branch: renamed refs/heads/a to refs/heads/b` 里的 a。
pub fn rename_from(message: &str) -> Option<String> {
    let rest = message.split_once("renamed ")?.1;
    let (from, _) = rest.rsplit_once(" to ")?;
    Some(short_name(from.trim()))
}

/// 完整的提交号：SHA-1 40 位，SHA-256 64 位。
pub fn is_hash(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// 分支名去掉 `refs/heads/`，完整的哈希只留前 8 位。
pub fn short_name(name: &str) -> String {
    if is_hash(name) {
        return short(name).to_string();
    }
    name.strip_prefix("refs/heads/").unwrap_or(name).to_string()
}

pub fn deleted_step(name: &str, id: &str, at: i64) -> Step {
    Step {
        at,
        op: Op::Deleted,
        branch: Some(name.to_string()),
        id: id.to_string(),
        subject: String::new(),
        old: None,
        message: String::new(),
        branch_message: None,
        off: false,
        gone: false,
        from: Source::Kuai,
    }
}

/// 列不列这一步：
/// - 变基中间的每一步（start、pick）都在分支上的不列，结果在「变基完成」那一条里；
/// - 原地不动的重置（`git stash` 里会做一次 `reset --hard HEAD`）不列。
pub fn shown(step: &Step) -> bool {
    let idle_reset =
        step.op == Op::Reset && step.old.as_ref().is_some_and(|(old, _)| *old == step.id);
    !(intermediate(&step.message) && !step.off) && !idle_reset
}

/// 零散的提交排成一列，新的在前。贮藏的提交有两三个父提交、说明是 `WIP on …`、`On …`。
pub fn to_loose_steps(rows: Vec<crate::repo::CommitRow>) -> Vec<Step> {
    let mut steps: Vec<Step> = rows
        .into_iter()
        .map(|row| {
            let stash = row.parents.len() >= 2
                && (row.subject.starts_with("WIP on ") || row.subject.starts_with("On "));
            Step {
                at: row.time,
                op: if stash { Op::Stash } else { Op::Loose },
                branch: None,
                id: row.id,
                subject: row.subject,
                old: None,
                message: String::new(),
                branch_message: None,
                off: true,
                gone: false,
                from: Source::Unknown,
            }
        })
        .collect();
    steps.sort_by_key(|step| std::cmp::Reverse(step.at));
    steps
}

/// 这一步是不是 Kuai 做的：Kuai 执行的命令（开始、结束的 Unix 秒）里有时间对得上的。主机的钟可能
/// 差一点，前后各放宽几秒。活动记录开始（`since`）之前的不知道。
pub fn source(step: &Step, since: i64, spans: &[(i64, i64)]) -> Source {
    const SLACK: i64 = 3;
    if step.op == Op::Deleted {
        return Source::Kuai;
    }
    if step.at < since - SLACK {
        return Source::Unknown;
    }
    match spans
        .iter()
        .any(|(start, end)| step.at >= start - SLACK && step.at <= end + SLACK)
    {
        true => Source::Kuai,
        false => Source::Terminal,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MARK, Op, Raw, Source, classify, deleted_step, intermediate, merge, rename_from, shown,
        source, to_loose_steps,
    };

    /// 记录的输出（kuaid 那边解析，这里拿同样的写法造）
    fn parse_reflog(text: &str) -> Vec<Raw> {
        crate::repo::parse_reflog(text.as_bytes())
    }

    const LOG: &str = concat!(
        "c3\0HEAD@{300}\0reset: moving to c1\0step 1\n",
        "c3\0feature@{300}\0reset: moving to c1\0step 1\n",
        "c2c2c2c\0HEAD@{200}\0commit: step 2\0step 2\n",
        "c2c2c2c\0feature@{200}\0commit: step 2\0step 2\n",
        "c1c1c1c\0HEAD@{100}\0checkout: moving from main to feature\0step 1\n",
        "c1c1c1c\0feature@{90}\0branch: Created from HEAD\0step 1\n",
    );

    #[test]
    fn 读记录_合并_head_和分支上的同一步() {
        // 前两行的哈希太短，不算
        let raws = parse_reflog(LOG);
        assert_eq!(raws.len(), 4);
        assert_eq!(raws[0].reference, "HEAD");
        assert_eq!(raws[1].reference, "feature");
        assert_eq!(raws[1].time, 200);
        let log = LOG.replace("c3\0", "c3c3c3c\0");
        let steps = merge(parse_reflog(&log));
        let ops: Vec<Op> = steps.iter().map(|s| s.op).collect();
        assert_eq!(ops, [Op::Reset, Op::Commit, Op::Checkout, Op::NewBranch]);
        // 重置：动的是 feature，动之前在 c2（分支自己的上一条）
        assert_eq!(steps[0].branch.as_deref(), Some("feature"));
        assert_eq!(steps[0].old.as_ref().map(|o| o.0.as_str()), Some("c2c2c2c"));
        assert_eq!(steps[0].target(), "c2c2c2c");
        assert_eq!(steps[0].default_name(), "feature-before-reset");
        // 切换只在 HEAD 上
        assert_eq!(steps[2].branch, None);
        assert_eq!(steps[3].branch.as_deref(), Some("feature"));
        let (text, bold) = steps[0].content();
        assert_eq!(text, format!("{MARK}：c2c2c2c → c3c3c3c"));
        assert_eq!(bold.as_deref(), Some("feature"));
        let (text, bold) = steps[2].content();
        assert_eq!(text, format!("main → {MARK}"));
        assert_eq!(bold.as_deref(), Some("feature"));
    }

    #[test]
    fn 变基_head_和分支的话不一样也合并_中间步骤认得出() {
        let log = concat!(
            "n2n2n2n\0HEAD@{50}\0rebase (finish): returning to refs/heads/topic\0b\n",
            "n2n2n2n\0topic@{50}\0rebase (finish): refs/heads/topic onto 1111111111111111111111111111111111111111\0b\n",
            "n2n2n2n\0HEAD@{49}\0rebase (pick): b\0b\n",
            "1111111\0HEAD@{48}\0rebase (start): checkout main\0m\n",
            "o2o2o2o\0HEAD@{40}\0commit: b\0b\n",
            "o2o2o2o\0topic@{40}\0commit: b\0b\n",
        );
        let steps = merge(parse_reflog(log));
        assert_eq!(steps[0].op, Op::Rebase);
        assert_eq!(steps[0].branch.as_deref(), Some("topic"));
        assert_eq!(steps[0].target(), "o2o2o2o");
        assert_eq!(steps[0].default_name(), "topic-before-rebase");
        assert_eq!(steps[0].content().0, format!("{MARK} 变基到 11111111"));
        assert!(intermediate(&steps[1].message));
        assert!(intermediate(&steps[2].message));
        assert!(!intermediate(&steps[0].message));
        assert!(!intermediate("pull: Fast-forward"));
        assert!(intermediate("pull --rebase (pick): x"));
    }

    #[test]
    fn 认操作() {
        assert_eq!(classify("commit (amend): x"), Op::Amend);
        assert_eq!(classify("commit (initial): x"), Op::Commit);
        assert_eq!(classify("merge origin/main: Fast-forward"), Op::Merge);
        assert_eq!(classify("pull: Fast-forward"), Op::Pull);
        assert_eq!(
            classify("Branch: renamed refs/heads/a to refs/heads/b"),
            Op::Rename
        );
        assert_eq!(classify("branch: Reset to HEAD~1"), Op::Reset);
        assert_eq!(classify("cherry-pick: x"), Op::CherryPick);
        assert_eq!(classify("whatever"), Op::Other);
        assert_eq!(
            rename_from("Branch: renamed refs/heads/a to refs/heads/b").as_deref(),
            Some("a")
        );
    }

    #[test]
    fn 离开分离的_head_要找回的是离开前的提交() {
        // SHA-256 仓库的提交号 64 位，一样认
        for len in [40, 64] {
            let id = "4".repeat(len);
            let log = format!(
                "mmmmmmm\0HEAD@{{20}}\0checkout: moving from {id} to main\0main tip\n\
                 {id}\0HEAD@{{10}}\0commit: keep me\0keep me\n"
            );
            let steps = merge(parse_reflog(&log));
            assert_eq!(steps[0].target(), id);
            assert_eq!(steps[0].default_name(), "keep-me");
            assert_eq!(steps[0].content().0, format!("44444444 → {MARK}"));
        }
    }

    #[test]
    fn 零散的提交_认出贮藏() {
        let row = |id: &str, time: i64, parents: &[&str], subject: &str| crate::repo::CommitRow {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            time,
            subject: subject.into(),
            ..Default::default()
        };
        let steps = to_loose_steps(vec![
            row("aaaaaaa", 100, &["p1", "p2", "p3"], "On feature: wip"),
            row("bbbbbbb", 200, &["p1"], "lost work"),
        ]);
        assert_eq!(steps[0].op, Op::Loose);
        assert_eq!(steps[1].op, Op::Stash);
        assert_eq!(steps[1].content().0, "wip");
        assert_eq!(steps[1].default_name(), "wip");
    }

    #[test]
    fn 原地不动的重置和变基中间的步骤不列() {
        let log = concat!(
            "aaaaaaa\0HEAD@{30}\0reset: moving to HEAD\0x\n",
            "aaaaaaa\0HEAD@{20}\0rebase (pick): x\0x\n",
            "bbbbbbb\0HEAD@{10}\0commit: y\0y\n",
        );
        let steps = merge(parse_reflog(log));
        assert!(!shown(&steps[0]));
        assert!(!shown(&steps[1]));
        assert!(shown(&steps[2]));
        let mut off = steps[1].clone();
        off.off = true;
        assert!(shown(&off));
    }

    #[test]
    fn 来自_kuai_还是终端() {
        let mut step = deleted_step("x", "abc", 500);
        assert_eq!(source(&step, 0, &[]), Source::Kuai);
        step.op = Op::Commit;
        assert_eq!(source(&step, 600, &[]), Source::Unknown);
        assert_eq!(source(&step, 400, &[(498, 499)]), Source::Kuai);
        assert_eq!(source(&step, 400, &[(100, 200)]), Source::Terminal);
    }
}
