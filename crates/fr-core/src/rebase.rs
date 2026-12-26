//! 交互式变基：列出要整理的提交，按界面上排好的顺序和做法生成 git 的待办清单。
//!
//! git 的交互式变基是先把待办清单写进一个文件，再启动「清单编辑器」让人改。这里没有终端，
//! 所以把编辑器换成一小段 shell（[`EDITOR`]）：git 在后面接上清单文件的路径，它把标准输入
//! （我们排好的清单）写进那个文件。编辑器用 `-c sequence.editor=…` 给，不用环境变量，本机和
//! 服务器上的 git 都走得通（git 启动编辑器用的是 sh，Git for Windows 自带）。
//!
//! 清单和说明都不放进命令里：Git for Windows 经 sh 执行的命令（编辑器、清单里的 `exec`）超过
//! 8191 个字符就被截断（实测 git 2.53）。整理一百七十来个提交，旧的写法变基就失败；截在命令中间
//! 还可能变成另一条能执行的命令（比如只剩 `git commit --amend`，说明没改却像是成功了）。
//!
//! 改说明不用清单里的 `reword`：它要开编辑器。改成先 `pick`，再用一行 `exec` 修改刚放上去的
//! 那个提交：`git commit --amend -F` 读编辑器事先写在清单旁边的说明文件（带 `--allow-empty`：
//! 没有改动的提交变基时照样留着，改它的说明也得行）。
//!
//! 并入时两边的说明都留着的（[`Action::Squash`]）也不用 git 的 `squash`：它合并说明时把 `#` 开头的行（小标题、
//! `#12 …`）当注释删掉。写成 `fixup`，并完用一行 `exec` 把几条说明接上。
//!
//! 合并提交不能这样整理：清单里的 `pick` 重放不了合并提交，保留合并关系要用 `--rebase-merges`
//! 的另一套清单。范围里有合并提交时界面不打开整理（见 [`Candidate::parents`]）。

/// 对一个提交做什么。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// 原样保留
    Pick,
    /// 保留，说明换成这个
    Reword(String),
    /// 并入更早的那个提交，两边的说明都留着
    Squash,
    /// 并入更早的那个提交，这一条的说明不要了
    Fixup,
    /// 重放到这里停下：改内容、暂存，继续时并进这个提交
    Edit,
    /// 重放到这里停下，把这个提交的改动放回工作区，分几次重新提交（清单里也是 `edit`，
    /// 另在清单旁边的 `fr-split` 里记一笔，见 [`Paused::split`]）
    Split,
    /// 丢掉这个提交
    Drop,
}

/// 清单里的一项。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    /// 完整哈希
    pub id: String,
    pub action: Action,
}

/// 要整理的一个提交（`base..HEAD` 里的）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Candidate {
    pub id: String,
    /// 父提交有几个；多于一个是合并提交
    pub parents: usize,
    pub author: String,
    /// 作者时间，Unix 秒
    pub time: i64,
    /// 完整说明（去掉了末尾的空行）
    pub message: String,
}

impl Candidate {
    /// 说明的第一行。
    pub fn subject(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }
}

/// 列出 `base` 之后到 HEAD 的提交，新的在前。字段用 0x1f 分隔，提交之间是 NUL。
pub fn list_args(base: &str) -> Vec<String> {
    vec![
        "log".into(),
        "-z".into(),
        "--format=%H%x1f%P%x1f%an%x1f%at%x1f%B".into(),
        format!("{base}..HEAD"),
        "--".into(),
    ]
}

/// 每个提交改了几个文件：`\x01哈希` 一行，后面是它的文件，一行一个（用 [`parse_counts`] 读）。
pub fn counts_args(base: &str) -> Vec<String> {
    vec![
        "log".into(),
        "--format=%x01%H".into(),
        "--name-only".into(),
        format!("{base}..HEAD"),
        "--".into(),
    ]
}

/// 解析 [`counts_args`] 的输出。
pub fn parse_counts(out: &[u8]) -> std::collections::HashMap<String, usize> {
    let mut counts = std::collections::HashMap::new();
    let mut current: Option<String> = None;
    for line in String::from_utf8_lossy(out).lines() {
        if let Some(id) = line.strip_prefix('\x01') {
            current = Some(id.trim().to_string());
            counts.insert(id.trim().to_string(), 0);
        } else if !line.trim().is_empty()
            && let Some(id) = &current
            && let Some(count) = counts.get_mut(id)
        {
            *count += 1;
        }
    }
    counts
}

/// 解析 [`list_args`] 的输出。
pub fn parse_list(out: &[u8]) -> Vec<Candidate> {
    String::from_utf8_lossy(out)
        .split('\0')
        .filter_map(|record| {
            let record = record.trim_start_matches('\n');
            let mut fields = record.splitn(5, '\x1f');
            let id = fields.next().filter(|id| !id.is_empty())?;
            let parents = fields.next()?.split_ascii_whitespace().count();
            let author = fields.next()?;
            let time = fields.next()?.parse().unwrap_or(0);
            let message = fields.next().unwrap_or("").trim_end().to_string();
            Some(Candidate {
                id: id.to_string(),
                parents,
                author: author.to_string(),
                time,
                message,
            })
        })
        .collect()
}

/// 清单有没有问题；有的话返回给用户看的原因。`items` 是旧的在前（git 清单的顺序）。
pub fn check(items: &[Item]) -> Result<(), Problem> {
    let kept = |item: &&Item| item.action != Action::Drop;
    let Some(first) = items.iter().find(kept) else {
        return Err(Problem::NothingLeft);
    };
    if matches!(first.action, Action::Squash | Action::Fixup) {
        return Err(Problem::NothingToMeldInto);
    }
    if items
        .iter()
        .any(|item| matches!(&item.action, Action::Reword(text) if text.trim().is_empty()))
    {
        return Err(Problem::EmptyMessage);
    }
    Ok(())
}

/// 清单的问题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// 全都丢掉了
    NothingLeft,
    /// 留下来的第一个提交要并入更早的，可它前面没有了
    NothingToMeldInto,
    /// 改了说明却没写内容
    EmptyMessage,
}

impl Problem {
    /// 给人看的原因。
    pub fn text(self) -> &'static str {
        match self {
            Problem::NothingLeft => crate::i18n::tr("至少保留一个提交。"),
            Problem::NothingToMeldInto => crate::i18n::tr("最早的提交下方没有可并入的提交。"),
            Problem::EmptyMessage => crate::i18n::tr("「修改说明」的提交说明不能为空。"),
        }
    }
}

/// 改说明那行 `exec` 的前半截（[`Paused::reword_failed`] 按它认）。
const REWORD_EXEC: &str = "exec git commit --amend --allow-empty -q -F";

/// 起变基、继续变基时带上：编辑器是 `true`，git 当成编辑过，照默认的规矩会把说明里 `#` 开头的行全删掉。
/// 这样只去掉它自己在末尾加的那段（冲突的文件），认剪刀线。
pub const KEEP_LINES: [&str; 2] = ["-c", "commit.cleanup=scissors"];

/// 要并入的提交（[`Action::Squash`]）的完整说明，按提交的完整哈希。
pub type Notes = std::collections::HashMap<String, String>;

/// 清单的每一行，旧的在前，和写在清单旁边的 `fr-msg-1`、`fr-msg-2`……（[`input`] 交给编辑器写下）。丢掉的
/// 提交写成 `drop`，这样 git 报告里看得到。改说明的、并入后接说明的，都用一行 `exec` 从 `fr-msg-k` 里读。
///
/// `moved` 是要跟着一起移动的别的分支：（它指着的提交，完整的引用名）。在那个提交（连同并进它的
/// 那几个）重放完以后写一行 `update-ref`（git 2.38 起；`--update-refs` 自己生成的那几行在我们
/// 换掉清单时就没了，所以自己写）。提交被丢掉的，分支落在它前面那个提交上。
fn todo(items: &[Item], moved: &[(String, String)], notes: &Notes) -> (Vec<String>, Vec<Vec<u8>>) {
    let mut lines = Vec::new();
    let mut texts: Vec<Vec<u8>> = Vec::new();
    // 并进前一个提交的几条说明，等这一组并完再接上
    let mut melded = String::new();
    let meld = |melded: &mut String, lines: &mut Vec<String>, texts: &mut Vec<Vec<u8>>| {
        if melded.is_empty() {
            return;
        }
        texts.push(std::mem::take(melded).into_bytes());
        // 前一个提交的说明在这时读：中途停下时可能改过。不跑提交前的钩子（git 的 squash 也不跑）
        lines.push(format!(
            "exec {{ git log -1 --format=%B; cat \"$(git rev-parse --git-path \
             rebase-merge/fr-msg-{})\"; }} | git commit --amend --allow-empty --no-verify -q -F -",
            texts.len()
        ));
    };
    // 等着写的 `update-ref`：后面紧跟着并入的提交时，等它们并完再写
    let mut pending: Vec<&str> = Vec::new();
    for item in items {
        // 丢弃行不触发：它后面仍可能有并进前一个提交的行（界面允许跳过丢弃行并入）
        if !matches!(item.action, Action::Squash | Action::Fixup | Action::Drop) {
            meld(&mut melded, &mut lines, &mut texts);
            lines.extend(pending.drain(..).map(|name| format!("update-ref {name}")));
        }
        match &item.action {
            Action::Pick => lines.push(format!("pick {}", item.id)),
            Action::Squash => {
                lines.push(format!("fixup {}", item.id));
                let note = notes.get(&item.id).map_or("", |note| note.trim());
                if !note.is_empty() {
                    melded.push_str(&format!("\n{}\n", note.replace('\r', "")));
                }
            }
            Action::Fixup => lines.push(format!("fixup {}", item.id)),
            Action::Edit | Action::Split => lines.push(format!("edit {}", item.id)),
            Action::Drop => lines.push(format!("drop {}", item.id)),
            Action::Reword(text) => {
                texts.push(format!("{}\n", text.trim_end().replace('\r', "")).into_bytes());
                lines.push(format!("pick {}", item.id));
                lines.push(format!(
                    "{REWORD_EXEC} \"$(git rev-parse --git-path rebase-merge/fr-msg-{})\"",
                    texts.len()
                ));
            }
        }
        pending.extend(
            moved
                .iter()
                .filter(|(id, _)| *id == item.id)
                .map(|(_, name)| name.as_str()),
        );
    }
    meld(&mut melded, &mut lines, &mut texts);
    lines.extend(pending.drain(..).map(|name| format!("update-ref {name}")));
    (lines, texts)
}

/// 清单编辑器（git 在后面接上清单文件的路径）。标准输入的第一行是各条新说明的字节数，接着是
/// 这几条说明，然后一行是要拆分的提交（空格分开，可以是空行），最后是清单：按字节数把说明一条条
/// 写到清单旁边的 `fr-msg-1`、`fr-msg-2`……，要拆分的提交写进 `fr-split`（变基结束、中止时 git
/// 连同清单一起删掉），剩下的写进清单。`read` 和 `dd bs=1` 一次读一个字节，不会多读走后面的。
/// 另放一个空的 `fr-curate`：停下时认得出这是「整理提交」起的变基（[`Paused::curating`]）。
const EDITOR: &str = r#"f(){ d=$(dirname "$1"); : > "$d/fr-curate"; read -r lens; i=0; for n in $lens; do i=$((i+1)); dd bs=1 count="$n" of="$d/fr-msg-$i" 2>/dev/null || return 1; done; read -r split; [ -z "$split" ] || printf '%s\n' $split > "$d/fr-split"; cat > "$1"; }; f"#;

/// `git rebase -i` 的参数：把 `base` 之后的提交重做，清单和新的说明（[`input`]）从标准输入给。
/// 总是带 `--autostash`：工作区干净时它什么都不做，有改动时先贮藏、做完放回去。
pub fn args(base: &str) -> Vec<String> {
    let editor = format!("sequence.editor={EDITOR}");
    [
        KEEP_LINES.as_slice(),
        &["-c", &editor, "rebase", "-i", "--autostash", base],
    ]
    .concat()
    .into_iter()
    .map(String::from)
    .collect()
}

/// [`args`] 给人看的写法（活动记录、失败的详情）：不露出清单编辑器那段脚本。
pub fn shown(base: &str) -> String {
    format!("git rebase -i --autostash {base}")
}

/// 交给 [`args`] 的标准输入（格式见 [`EDITOR`]），`items` 是旧的在前；`moved` 见 [`todo`]。
pub fn input(items: &[Item], moved: &[(String, String)], notes: &Notes) -> Vec<u8> {
    let (lines, messages) = todo(items, moved, notes);
    let lens: Vec<String> = messages.iter().map(|text| text.len().to_string()).collect();
    let mut out = lens.join(" ").into_bytes();
    out.push(b'\n');
    for text in &messages {
        out.extend_from_slice(text);
    }
    let split: Vec<&str> = items
        .iter()
        .filter(|item| item.action == Action::Split)
        .map(|item| item.id.as_str())
        .collect();
    out.extend_from_slice(split.join(" ").as_bytes());
    out.push(b'\n');
    for line in lines {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    out
}

/// 变基停在一半时的情况（[`read_state`] 读出来的）。只按 `REBASE_HEAD` 认（[`crate::state`]）认
/// 不全：清单里的 `break`、`exec` 失败停下时没有它，变基目录却在。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Paused {
    /// 停在 `edit` 上：这个提交已经放上去了（`amend` 里记的就是它），改完暂存，继续时并进去
    pub amend: Option<String>,
    /// 停在哪个提交上（清单里写的那个，重放之前的哈希）
    pub stopped: Option<String>,
    /// 第几步、共几步
    pub step: Option<(u32, u32)>,
    /// 正在变基的分支（`refs/heads/…`；分离的 HEAD 上变基时没有）
    pub branch: Option<String>,
    /// 变基开始前 HEAD 在哪
    pub orig_head: Option<String>,
    /// 这一次整理里要拆分的提交（重放之前的哈希）
    pub split: Vec<String>,
    /// 现在的 HEAD
    pub head: String,
    /// 一并移动的分支（`--update-refs`、清单里的 `update-ref`）：（完整引用名，变基开始前指着的提交）
    pub moved: Vec<(String, String)>,
    /// 是「整理提交」起的变基（变基目录里有 [`EDITOR`] 放的 `fr-curate`）：界面上叫「整理」。
    /// 终端里、别处起的变基没有它
    pub curating: bool,
    /// 停在清单里「改说明」那行 `exec` 上（钩子拒绝了）：新说明没有应用，继续会保留旧说明
    pub reword_failed: bool,
}

impl Paused {
    /// 停在一个要拆分的提交上。
    pub fn splitting(&self) -> bool {
        self.amend.is_some()
            && self
                .stopped
                .as_ref()
                .is_some_and(|stopped| self.split.iter().any(|id| id == stopped))
    }

    /// 要拆分的提交刚放上去，改动还没放回工作区（HEAD 还是它）。
    pub fn split_pending(&self) -> bool {
        self.splitting() && self.amend.as_deref() == Some(self.head.as_str())
    }
}

/// 问变基目录在哪的 git 参数：输出两行，`rebase-merge` 和 `rebase-apply`（相对仓库根目录），交给
/// [`read_state`]。
pub fn paths_args() -> Vec<String> {
    [
        "rev-parse",
        "--git-path",
        "rebase-merge",
        "--git-path",
        "rebase-apply",
    ]
    .map(String::from)
    .to_vec()
}

/// 变基目录；不在变基时 None。`paths` 是 [`paths_args`] 的输出。
fn state_dir(root: &std::path::Path, paths: &[u8]) -> Option<std::path::PathBuf> {
    let text = String::from_utf8_lossy(paths);
    let mut lines = text.lines().map(|line| root.join(line.trim()));
    let (merge, apply) = (lines.next()?, lines.next()?);
    match () {
        _ if merge.is_dir() => Some(merge),
        _ if apply.join("rebasing").is_file() => Some(apply),
        _ => None,
    }
}

/// 变基还没做完（停着，或正在做）。`paths` 是 [`paths_args`] 的输出。
pub fn under_way(root: &std::path::Path, paths: &[u8]) -> bool {
    state_dir(root, paths).is_some()
}

/// 读变基停在哪（见 [`Paused`]）：`paths` 是 [`paths_args`] 的输出，`head` 是现在的 HEAD。不在变基时
/// None。`rebase-apply` 也是 `git am` 用的目录，里面有 `rebasing` 才是变基。
pub fn read_state(root: &std::path::Path, paths: &[u8], head: &str) -> Option<Paused> {
    let dir = state_dir(root, paths)?;
    let read = |name: &str| {
        let bytes = std::fs::read(dir.join(name)).ok()?;
        Some(String::from_utf8_lossy(&bytes).trim().to_string())
    };
    let filled = |name: &str| read(name).filter(|value| !value.is_empty());
    let number = |name: &str| read(name).and_then(|value| value.parse().ok());
    let words = |name: &str| -> Vec<String> {
        let value = read(name).unwrap_or_default();
        value.split_ascii_whitespace().map(String::from).collect()
    };
    // 每个分支三行：引用名、开始前的位置、移过去以后的位置（还没移时是全 0）
    let moved = (words("update-refs").as_chunks::<3>().0.iter())
        .map(|[name, from, _]| (name.clone(), from.clone()))
        .collect();
    let last_done = read("done").and_then(|done| done.lines().last().map(str::to_string));
    Some(Paused {
        amend: filled("amend"),
        stopped: filled("stopped-sha"),
        step: number("msgnum").zip(number("end")),
        branch: filled("head-name").filter(|name| name.starts_with("refs/")),
        orig_head: filled("orig-head"),
        split: words("fr-split"),
        head: head.to_string(),
        moved,
        curating: dir.join("fr-curate").exists(),
        reword_failed: last_done.is_some_and(|line| line.starts_with(REWORD_EXEC)),
    })
}

/// 多选的提交压缩成一个：`picked` 是选中的提交和各自的父提交，按提交列表的顺序（新的在前）。要是一条线上
/// 连着的一段（每个的第一个父提交就是下一个）、没有合并提交、最旧的那个有父提交；能的话回整理的起点
/// （最旧的那个的父提交），交给整理提交（最旧的保留，其余并入）。
pub fn squash_base(picked: &[(String, Vec<String>)]) -> Result<String, &'static str> {
    use crate::i18n::tr;
    let (Some(oldest), true) = (picked.last(), picked.len() >= 2) else {
        return Err(tr("请至少选中两个提交"));
    };
    if picked.iter().any(|(_, parents)| parents.len() > 1) {
        return Err(tr("无法压缩：所选提交含合并提交"));
    }
    for pair in picked.windows(2) {
        let ((_, parents), (older, _)) = (&pair[0], &pair[1]);
        if parents.first() != Some(older) {
            return Err(tr("仅能压缩连续的提交"));
        }
    }
    if oldest.1.is_empty() {
        return Err(tr("无法压缩：所选提交含根提交"));
    }
    Ok(format!("{}^", oldest.0))
}

/// 「并入之前的提交」里的一个候选（`repo.impact` 读的当前分支最近的提交，新的在前）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FixupRow {
    pub id: String,
    pub subject: String,
    pub author: String,
    /// 作者时间，Unix 秒
    pub time: i64,
    /// 待推送（当前分支有、上游还没有）
    pub unpushed: bool,
    /// 不能选的原因
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<&'static str>,
}

/// 候选的提交（新的在前）。遇到合并提交起，它和它之前的都不能选：并入要把所选提交之后的提交重放一遍，
/// 重放不了合并提交。推送过的数不清时都不标。
pub fn fixup_rows(impact: crate::repo::Impact) -> Vec<FixupRow> {
    let known = impact.pushed.is_some();
    let mut blocked = None;
    (impact.commits.into_iter())
        .map(|listed| {
            let commit = listed.commit;
            let merge = commit.parents.len() > 1;
            if merge && blocked.is_none() {
                blocked = Some(crate::i18n::tr("无法并入：其后有合并提交"));
            }
            FixupRow {
                unpushed: known && !listed.pushed,
                blocked: match merge {
                    true => Some(crate::i18n::tr("合并提交")),
                    false => blocked,
                },
                id: commit.id,
                subject: commit.subject,
                author: commit.author,
                time: commit.time,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 数每个提交改了几个文件() {
        let out = "\u{1}aaa\n\nsrc/a.rs\nsrc/b.rs\n\u{1}bbb\n\u{1}ccc\n\nREADME.md\n";
        let counts = parse_counts(out.as_bytes());
        assert_eq!(counts.get("aaa"), Some(&2));
        assert_eq!(counts.get("bbb"), Some(&0));
        assert_eq!(counts.get("ccc"), Some(&1));
    }

    fn item(id: &str, action: Action) -> Item {
        Item {
            id: id.into(),
            action,
        }
    }

    #[test]
    fn 清单按做法写() {
        let notes = Notes::from([("b2".to_string(), "标题\r\n\r\n## 小节\n".to_string())]);
        let (lines, texts) = todo(
            &[
                item("a1", Action::Pick),
                item("b2", Action::Squash),
                item("c3", Action::Fixup),
                item("d4", Action::Drop),
                item(
                    "e5",
                    Action::Reword("新的说明\n\n正文里有 '引号' 和 \\ 反斜杠".into()),
                ),
                item("f6", Action::Edit),
                item("g7", Action::Split),
            ],
            &[],
            &notes,
        );
        assert_eq!(
            lines,
            vec![
                "pick a1",
                "fixup b2",
                "fixup c3",
                "drop d4",
                r#"exec { git log -1 --format=%B; cat "$(git rev-parse --git-path rebase-merge/fr-msg-1)"; } | git commit --amend --allow-empty --no-verify -q -F -"#,
                "pick e5",
                r#"exec git commit --amend --allow-empty -q -F "$(git rev-parse --git-path rebase-merge/fr-msg-2)""#,
                "edit f6",
                "edit g7",
            ]
        );
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0], "\n标题\n\n## 小节\n".as_bytes());
    }

    #[test]
    fn 一并移动的分支写在它那个提交并完以后() {
        let moved = [
            ("a1".to_string(), "refs/heads/one".to_string()),
            ("b2".to_string(), "refs/heads/two".to_string()),
            ("d4".to_string(), "refs/heads/four".to_string()),
        ];
        let (lines, _) = todo(
            &[
                item("a1", Action::Pick),
                item("b2", Action::Fixup),
                item("c3", Action::Pick),
                item("d4", Action::Drop),
            ],
            &moved,
            &Notes::new(),
        );
        // a1 后面跟着并入的 b2：两个分支都等并完再写；d4 丢掉了，分支落在它前面的提交上
        assert_eq!(
            lines,
            vec![
                "pick a1",
                "fixup b2",
                "update-ref refs/heads/one",
                "update-ref refs/heads/two",
                "pick c3",
                "drop d4",
                "update-ref refs/heads/four",
            ]
        );
    }

    #[test]
    fn 丢弃行夹在提交和并入它的行之间不提前写引用() {
        let moved = [("a1".to_string(), "refs/heads/one".to_string())];
        let (lines, _) = todo(
            &[
                item("a1", Action::Pick),
                item("b2", Action::Drop),
                item("c3", Action::Fixup),
            ],
            &moved,
            &Notes::new(),
        );
        assert_eq!(
            lines,
            vec![
                "pick a1",
                "drop b2",
                "fixup c3",
                "update-ref refs/heads/one"
            ]
        );
    }

    /// 在 `root` 下按 git 的样子摆一个变基目录（`rebase-merge`），写进这几个文件。
    fn rebase_dir(root: &std::path::Path, files: &[(&str, &str)]) {
        let dir = root.join("rebase-merge");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, value) in files {
            std::fs::write(dir.join(name), value).unwrap();
        }
    }

    #[test]
    fn 读出变基停在哪() {
        let root = std::env::temp_dir().join(format!("fr-rebase-state-{}", std::process::id()));
        let paths = b"rebase-merge\nrebase-apply\n";
        assert_eq!(read_state(&root.join("none"), paths, "h"), None);
        let files = [
            ("amend", "aaa1\n"),
            ("stopped-sha", "bbb2\n"),
            ("msgnum", "2\n"),
            ("end", "5\n"),
            ("head-name", "refs/heads/main\n"),
            ("orig-head", "ccc3\n"),
            ("fr-split", "bbb2\nddd4\n"),
            ("fr-curate", ""),
        ];
        rebase_dir(&root, &files);
        let paused = read_state(&root, paths, "aaa1").unwrap();
        assert!(paused.curating);
        assert_eq!(paused.amend.as_deref(), Some("aaa1"));
        assert_eq!(paused.stopped.as_deref(), Some("bbb2"));
        assert_eq!(paused.step, Some((2, 5)));
        assert_eq!(paused.branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(paused.orig_head.as_deref(), Some("ccc3"));
        assert_eq!(paused.split, ["bbb2", "ddd4"]);
        assert!(paused.splitting() && paused.split_pending());
        // 改动放回工作区以后 HEAD 退了一步
        let later = Paused {
            head: "eee5".into(),
            ..paused.clone()
        };
        assert!(later.splitting() && !later.split_pending());
        // `break` 停下：没有 amend、stopped-sha；分离的 HEAD 上变基没有分支
        let files = [
            ("msgnum", "1\n"),
            ("end", "3\n"),
            ("head-name", "detached HEAD\n"),
        ];
        rebase_dir(&root, &files);
        let paused = read_state(&root, paths, "fff6").unwrap();
        assert_eq!((paused.amend, paused.stopped), (None, None));
        assert_eq!(paused.branch, None);
        // 没有 fr-curate：不是「整理提交」起的
        assert!(!paused.curating);
        assert!(!Paused::default().splitting());
        // update-refs：每个分支三行（引用名、开始前、移过去以后）
        let refs = "refs/heads/x\naaa\n000\nrefs/heads/y\nbbb\nccc\n";
        rebase_dir(&root, &[("update-refs", refs)]);
        let paused = read_state(&root, paths, "h").unwrap();
        assert_eq!(
            paused.moved,
            [
                ("refs/heads/x".to_string(), "aaa".to_string()),
                ("refs/heads/y".to_string(), "bbb".to_string()),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 标准输入先写说明的字节数和说明_再写清单() {
        let input = input(
            &[
                item("a1", Action::Reword("一\r\n二\n\n".into())),
                item("b2", Action::Pick),
                item("c3", Action::Reword("x".into())),
            ],
            &[],
            &Notes::new(),
        );
        let text = String::from_utf8(input).unwrap();
        // 「一\n二\n」是 8 个字节（汉字 3 个字节）；去掉了 \r 和末尾的空行，末尾补一个换行。
        // 说明后面一行是要拆分的提交，这里没有，是空行
        assert!(
            text.starts_with("8 2\n一\n二\nx\n\npick a1\nexec "),
            "{text}"
        );
        assert!(text.ends_with("fr-msg-2)\"\n"), "{text}");
        let split = super::input(
            &[item("a1", Action::Split), item("b2", Action::Split)],
            &[],
            &Notes::new(),
        );
        assert_eq!(
            String::from_utf8(split).unwrap(),
            "\na1 b2\nedit a1\nedit b2\n"
        );
    }

    #[test]
    fn 清单的问题查得出来() {
        assert_eq!(check(&[item("a", Action::Pick)]), Ok(()));
        assert_eq!(check(&[item("a", Action::Drop)]), Err(Problem::NothingLeft));
        assert_eq!(
            check(&[item("a", Action::Drop), item("b", Action::Squash)]),
            Err(Problem::NothingToMeldInto)
        );
        assert_eq!(
            check(&[
                item("a", Action::Pick),
                item("b", Action::Reword(" ".into()))
            ]),
            Err(Problem::EmptyMessage)
        );
    }

    #[test]
    fn 解析要整理的提交() {
        let out = "c3\x1fb2\x1f张伟\x1f1700000200\x1f第三个\n\n有正文\n\0\
                   b2\x1fa1 x9\x1fAlice\x1f1700000100\x1f合并\n\0";
        let list = parse_list(out.as_bytes());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "c3");
        assert_eq!(list[0].subject(), "第三个");
        assert_eq!(list[0].message, "第三个\n\n有正文");
        assert_eq!(list[1].parents, 2);
    }

    /// 清单从标准输入给：三个提交各改成 12000 字的说明，合起来超过 Windows 一条命令的长度上限。
    #[test]
    fn 改的说明很长也不占命令行() {
        let dir = std::env::temp_dir().join(format!("fr-rebase-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        let mut ids = Vec::new();
        for n in 0..4 {
            git(&["commit", "-q", "--allow-empty", "-m", &format!("c{n}")]);
            let id = String::from_utf8(git(&["rev-parse", "HEAD"])).unwrap();
            ids.push(id.trim().to_string());
        }
        let base = ids.remove(0);
        let long = |n: usize| format!("说明{n} {}", "长".repeat(12000));
        let items: Vec<Item> = ids
            .iter()
            .enumerate()
            .map(|(n, id)| item(id, Action::Reword(long(n))))
            .collect();
        let (running, _) =
            crate::exec::spawn(&dir, &args(&base), Some(input(&items, &[], &Notes::new())))
                .unwrap();
        let (_, finished) = running.collect().unwrap();
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let body = String::from_utf8(git(&["log", "-1", "--format=%B"])).unwrap();
        assert_eq!(body.trim_end(), long(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真的跑一遍：调顺序、并入、丢弃、改说明（说明里有引号、反斜杠、百分号和换行）。
    #[test]
    fn 按清单变基() {
        let dir = std::env::temp_dir().join(format!("fr-rebase-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        let commit = |name: &str| {
            std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", name]);
            String::from_utf8(git(&["rev-parse", "HEAD"]))
                .unwrap()
                .trim()
                .to_string()
        };
        let base = commit("base");
        let (a, b, c, d) = (commit("a"), commit("b"), commit("c"), commit("d"));

        let listed = parse_list(&{
            let args = list_args(&base);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            git(&args)
        });
        let ids: Vec<&str> = listed.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, [&d, &c, &b, &a], "新的在前");

        // a 改说明；c 挪到 b 前面并且并入 a；b 丢掉；d 留着
        let message = "改过的说明：100% 'ok' \\n 不是换行\n\n第二段";
        let items = [
            item(&a, Action::Reword(message.into())),
            item(&c, Action::Fixup),
            item(&b, Action::Drop),
            item(&d, Action::Pick),
        ];
        assert_eq!(check(&items), Ok(()));
        let (running, _) =
            crate::exec::spawn(&dir, &args(&base), Some(input(&items, &[], &Notes::new())))
                .unwrap();
        let (_, finished) = running.collect().unwrap();
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);

        let log = String::from_utf8(git(&["log", "--format=%s", "main"])).unwrap();
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            ["d", "改过的说明：100% 'ok' \\n 不是换行", "base"]
        );
        let body = String::from_utf8(git(&["log", "-1", "--format=%B", "HEAD~1"])).unwrap();
        assert_eq!(body.trim_end(), message);
        // b 丢了，c 的内容并进了改过说明的那个提交
        assert!(!dir.join("b.txt").exists());
        let files =
            String::from_utf8(git(&["show", "--format=", "--name-only", "HEAD~1"])).unwrap();
        assert_eq!(files.lines().collect::<Vec<_>>(), ["a.txt", "c.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 并入：几条说明都留着，`#` 开头的行一行不少；停下时改过的说明也认。
    #[test]
    fn 并入时说明一行不少() {
        let dir = std::env::temp_dir().join(format!("fr-rebase-meld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        let text = |args: &[&str]| String::from_utf8(git(args)).unwrap().trim().to_string();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        let commit = |name: &str, message: &str| {
            std::fs::write(dir.join(name), name).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "--cleanup=whitespace", "-m", message]);
            text(&["rev-parse", "HEAD"])
        };
        let base = commit("base", "base");
        let a = commit("a", "#12 先做\n\n## 说明\n- 一");
        let b = commit("b", "再做\n\n#34 顺带修了\n; 分号");
        let c = commit("c", "不要的说明");
        let d = commit("d", "## 三\n\n正文");
        let e = commit("e", "e");
        let f = commit("f", "# f");
        git(&["branch", "mid", &d]);
        let listed = list_args(&base);
        let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
        let notes: Notes = (parse_list(&git(&listed)).into_iter())
            .map(|commit| (commit.id, commit.message))
            .collect();
        let items = [
            item(&a, Action::Pick),
            item(&b, Action::Squash),
            item(&c, Action::Fixup),
            item(&d, Action::Squash),
            item(&e, Action::Reword("# 新的".into())),
            item(&f, Action::Squash),
        ];
        let moved = [(d.clone(), "refs/heads/mid".to_string())];
        let stdin = Some(input(&items, &moved, &notes));
        let (running, _) = crate::exec::spawn(&dir, &args(&base), stdin).unwrap();
        let (_, finished) = running.collect().unwrap();
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        assert_eq!(
            text(&["log", "-1", "--format=%B", "HEAD~1"]),
            "#12 先做\n\n## 说明\n- 一\n\n再做\n\n#34 顺带修了\n; 分号\n\n## 三\n\n正文"
        );
        assert_eq!(text(&["log", "-1", "--format=%B"]), "# 新的\n\n# f");
        assert_eq!(text(&["rev-parse", "mid"]), text(&["rev-parse", "HEAD~1"]));
        assert_eq!(text(&["rev-parse", "HEAD~2"]), base);
        assert!(
            ["a", "b", "c", "d", "e", "f"]
                .iter()
                .all(|name| dir.join(name).is_file())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真的跑一遍：一个提交停下修改，一个拆成两个，别的分支跟着移动；每次停下都读得出停在哪。
    #[test]
    fn 停下修改_拆分_一并移动分支() {
        let dir = std::env::temp_dir().join(format!("fr-rebase-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        let text = |args: &[&str]| String::from_utf8(git(args)).unwrap().trim().to_string();
        let run = |args: Vec<String>, stdin: Option<Vec<u8>>| {
            let (running, _) = crate::exec::spawn(&dir, &args, stdin).unwrap();
            running.collect().unwrap()
        };
        let state = || {
            let paths = run(paths_args(), None).0;
            read_state(&dir, &paths, &text(&["rev-parse", "HEAD"]))
        };
        let own = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        let commit = |files: &[(&str, &str)], message: &str| {
            for (name, content) in files {
                std::fs::write(dir.join(name), content).unwrap();
            }
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", message]);
            text(&["rev-parse", "HEAD"])
        };
        let base = commit(&[("base.txt", "base\n")], "base");
        let a = commit(&[("a.txt", "a\n")], "a");
        // b 改一个已有的文件、加一个新文件：拆成两个提交
        let b = commit(&[("base.txt", "base\nb\n"), ("b.txt", "b\n")], "b");
        let c = commit(&[("c.txt", "c\n")], "c");
        git(&["branch", "mid", &b]);
        assert_eq!(state(), None);

        let items = [
            item(&a, Action::Edit),
            item(&b, Action::Split),
            item(&c, Action::Pick),
        ];
        let moved = [(b.clone(), "refs/heads/mid".to_string())];
        let (_, finished) = run(args(&base), Some(input(&items, &moved, &Notes::new())));
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);

        // 停在 a 上：等着修改
        let paused = state().expect("停在 a 上");
        assert!(paused.curating, "整理提交起的变基认得出来");
        assert_eq!(paused.amend.as_deref(), Some(a.as_str()));
        assert_eq!(paused.stopped.as_deref(), Some(a.as_str()));
        assert_eq!(paused.step, Some((1, 4)));
        assert_eq!(paused.branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(paused.orig_head.as_deref(), Some(c.as_str()));
        assert_eq!(paused.split, [b.as_str()]);
        assert!(!paused.splitting());
        // 一并移动的分支和它原来在哪（撤销时退回去用）
        assert_eq!(paused.moved, [("refs/heads/mid".to_string(), b.clone())]);
        // 改了暂存，继续时并进 a
        std::fs::write(dir.join("a.txt"), "a\nmore\n").unwrap();
        git(&["add", "-A"]);
        let (_, finished) = run(own(&["rebase", "--continue"]), None);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);

        // 停在 b 上：要拆分，改动还没放回工作区
        let paused = state().expect("停在 b 上");
        assert!(paused.splitting() && paused.split_pending(), "{paused:?}");
        git(&["reset", "-q", "HEAD^"]);
        let paused = state().expect("改动放回去以后");
        assert!(paused.splitting() && !paused.split_pending());
        // 分两次提交
        git(&["add", "b.txt"]);
        git(&["commit", "-q", "-m", "b：新文件"]);
        // 还有没提交的改动时继续不了
        let (_, finished) = run(own(&["rebase", "--continue"]), None);
        assert_ne!(finished.code, Some(0));
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "b：改已有的文件"]);
        let (_, finished) = run(own(&["rebase", "--continue"]), None);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        assert_eq!(state(), None);

        let log = text(&["log", "--format=%s", "main"]);
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            ["c", "b：改已有的文件", "b：新文件", "a", "base"]
        );
        assert_eq!(text(&["show", "main~3:a.txt"]), "a\nmore");
        // mid 原来指着 b，现在落在 b 拆出来的最后一个提交上
        assert_eq!(text(&["rev-parse", "mid"]), text(&["rev-parse", "main~1"]));

        // 终端里起的 `git rebase -i`（编辑器是别的）停下：不算整理
        let edit_first = "sequence.editor=sed -i 1s/^pick/edit/";
        let (_, finished) = run(own(&["-c", edit_first, "rebase", "-i", &base]), None);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let paused = state().expect("停在第一个提交上");
        assert!(paused.amend.is_some() && !paused.curating, "{paused:?}");
        let (_, finished) = run(own(&["rebase", "--abort"]), None);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 改说明的 `exec` 被钩子拒绝：停下来，读得出新说明没应用。
    #[test]
    fn 改说明被钩子拒绝时认得出() {
        let dir = std::env::temp_dir().join(format!("fr-rebase-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        let text = |args: &[&str]| String::from_utf8(git(args)).unwrap().trim().to_string();
        let run = |args: Vec<String>, stdin: Option<Vec<u8>>| {
            let (running, _) = crate::exec::spawn(&dir, &args, stdin).unwrap();
            running.collect().unwrap()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        let commit = |name: &str, message: &str| {
            std::fs::write(dir.join(name), message).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", message]);
            text(&["rev-parse", "HEAD"])
        };
        let base = commit("base.txt", "base");
        let a = commit("a.txt", "a");
        // 钩子装在提交之后：只拦下改说明那一次
        let hook = dir.join(".git").join("hooks").join("commit-msg");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        // Linux 上钩子要可执行才运行
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let items = [item(&a, Action::Reword("新的说明".into()))];
        let (_, finished) = run(args(&base), Some(input(&items, &[], &Notes::new())));
        assert_ne!(finished.code, Some(0), "钩子拒绝时变基应当停下");
        let paths = run(paths_args(), None).0;
        let head = text(&["rev-parse", "HEAD"]);
        let paused = read_state(&dir, &paths, &head).expect("停在改说明那行上");
        assert!(paused.reword_failed, "{paused:?}");
        assert_eq!(text(&["log", "-1", "--format=%s"]), "a");
        let _ = run(["rebase", "--abort"].map(String::from).to_vec(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 并入的候选里合并提交和它之前的不能选() {
        use crate::repo::{CommitRow, Impact, ImpactCommit};
        let commit = |id: &str, parents: &[&str], subject: &str, pushed: bool| ImpactCommit {
            commit: CommitRow {
                id: id.into(),
                parents: parents.iter().map(|p| p.to_string()).collect(),
                author: "Alice".into(),
                time: 1_700_000_000,
                subject: subject.into(),
                ..Default::default()
            },
            pushed,
        };
        let impact = |pushed: Option<usize>| Impact {
            total: 3,
            pushed,
            commits: vec![
                commit("c3", &["b2"], "最新的", false),
                commit("b2", &["a1", "x9"], "合并 x", true),
                commit("a1", &[], "最早的", true),
            ],
        };
        let rows = fixup_rows(impact(Some(2)));
        assert_eq!(rows.len(), 3);
        assert!(rows[0].blocked.is_none() && rows[0].unpushed);
        assert_eq!(rows[1].blocked, Some("合并提交"));
        assert_eq!(rows[2].blocked, Some("无法并入：其后有合并提交"));
        assert!(!rows[2].unpushed);
        assert_eq!(rows[2].subject, "最早的");
        // 推送过的数不清：都不标
        assert!(fixup_rows(impact(None)).iter().all(|row| !row.unpushed));
    }

    #[test]
    fn 能不能压缩() {
        // c0 → c1 → c2 → c3 一条线（新的在前，每个的父提交是下一个）
        let row = |id: &str, parents: &[&str]| {
            (
                id.to_string(),
                parents.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            squash_base(&[row("c1", &["c2"]), row("c2", &["c3"])]),
            Ok("c2^".into())
        );
        // 中间隔着一个
        assert!(squash_base(&[row("c0", &["c1"]), row("c2", &["c3"])]).is_err());
        // 有合并提交
        assert!(squash_base(&[row("c0", &["c1", "x"]), row("c1", &["c2"])]).is_err());
        // 最早的是第一个提交
        assert_eq!(
            squash_base(&[row("c0", &["c1"]), row("c1", &[])]),
            Err("无法压缩：所选提交含根提交")
        );
        assert!(squash_base(&[row("c0", &["c1"])]).is_err());
    }
}
