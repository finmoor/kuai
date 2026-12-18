//! 分支、远程分支、标签和贮藏（stash）。

use serde::{Deserialize, Serialize};

/// 新分支名最长几个字
const NAME_MAX: usize = 40;

/// 从提交说明里取一个分支名：字母数字以外的换成 `-`，小写，最多 [`NAME_MAX`] 个字；取不出来用
/// `detached-<提交号>`。
pub fn branch_name_from(subject: &str, id: &str) -> String {
    let mut name = String::new();
    for ch in subject.chars() {
        let ch = match ch.is_alphanumeric() {
            true => ch.to_lowercase().next().unwrap_or(ch),
            false => '-',
        };
        if ch == '-' && (name.is_empty() || name.ends_with('-')) {
            continue;
        }
        if name.chars().count() >= NAME_MAX {
            break;
        }
        name.push(ch);
    }
    let name = name.trim_end_matches('-').to_string();
    match name.is_empty() {
        true => format!("detached-{}", &id[..id.len().min(7)]),
        false => name,
    }
}

/// 列出本地分支、远程分支和标签。字段之间用 0x1f 分隔；附注标签取它指向的提交（`*objectname`）。
pub fn args() -> Vec<String> {
    vec![
        "for-each-ref".into(),
        "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(symref)".into(),
        "refs/heads".into(),
        "refs/remotes".into(),
        "refs/tags".into(),
    ]
}

/// 列出贮藏。说明放最后（里面什么字符都可能有）；前一栏是贮藏提交的父提交，第一个是贮藏时的 HEAD。
pub fn stash_args() -> Vec<String> {
    [
        "stash",
        "list",
        "-z",
        "--format=%gd%x1f%H%x1f%ct%x1f%P%x1f%gs",
    ]
    .map(String::from)
    .to_vec()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refs {
    pub branches: Vec<Branch>,
    /// 远程分支，不含 `origin/HEAD` 这种符号引用
    pub remotes: Vec<Branch>,
    pub tags: Vec<Tag>,
    pub stashes: Vec<Stash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// 短名，比如 `main`、`origin/main`
    pub name: String,
    /// 指向的提交
    pub target: String,
    /// 当前检出的分支
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ahead: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub behind: u32,
    /// 上游分支已经不在了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    /// 指向的提交（附注标签已经解开）
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stash {
    /// `stash@{0}`
    pub selector: String,
    pub target: String,
    pub time: i64,
    /// 比如 `WIP on main: 1234abc 说明` 或 `On main: 自己写的说明`
    pub message: String,
    /// 贮藏时 HEAD 指向的提交（贮藏提交的第一个父提交）：提交图里把贮藏画在它上面
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// 提交图画着贮藏时贮藏的版本：各条的对象号和说明，按顺序（改名最新的一条只换说明，对象号不变）。
/// kuaid 的历史快照编号、界面判断要不要重读历史都用它。
pub fn stash_key(stashes: &[Stash]) -> String {
    let mut key = String::new();
    for stash in stashes {
        key.push_str(&stash.target);
        key.push('\t');
        key.push_str(&stash.message);
        key.push('\n');
    }
    key
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// [`args`] 的输出里各远程的默认分支（`refs/remotes/<远程>/HEAD` 指向的）：（远程，分支名）。
pub fn remote_heads(refs_out: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(refs_out)
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\x1f').collect();
            let remote = f
                .first()?
                .strip_prefix("refs/remotes/")?
                .strip_suffix("/HEAD")?;
            let target = f.get(6)?.strip_prefix("refs/remotes/")?;
            let branch = target.strip_prefix(remote)?.strip_prefix('/')?;
            (!branch.is_empty()).then(|| (remote.to_string(), branch.to_string()))
        })
        .collect()
}

/// 解析 [`args`] 和 [`stash_args`] 的输出。
pub fn parse(refs_out: &[u8], stash_out: &[u8]) -> Refs {
    let mut refs = Refs::default();
    for line in String::from_utf8_lossy(refs_out).lines() {
        let f: Vec<&str> = line.split('\x1f').collect();
        if f.len() < 6 {
            continue;
        }
        let (refname, object, peeled, head, upstream, track) = (f[0], f[1], f[2], f[3], f[4], f[5]);
        let target = if peeled.is_empty() { object } else { peeled }.to_string();
        if let Some(name) = refname.strip_prefix("refs/heads/") {
            let (ahead, behind, gone) = parse_track(track);
            refs.branches.push(Branch {
                name: name.to_string(),
                target,
                current: head == "*",
                upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
                ahead,
                behind,
                gone,
            });
        } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
            if name.ends_with("/HEAD") {
                continue;
            }
            refs.remotes.push(Branch {
                name: name.to_string(),
                target,
                current: false,
                upstream: None,
                ahead: 0,
                behind: 0,
                gone: false,
            });
        } else if let Some(name) = refname.strip_prefix("refs/tags/") {
            refs.tags.push(Tag {
                name: name.to_string(),
                target,
            });
        }
    }
    for record in String::from_utf8_lossy(stash_out).split('\0') {
        let record = record.trim_start_matches('\n');
        let f: Vec<&str> = record.splitn(5, '\x1f').collect();
        // 五栏：第四栏是父提交。四栏的是没有父提交那一栏的旧写法
        let (parents, message) = match f.as_slice() {
            [_, _, _, parents, message] => (*parents, *message),
            [_, _, _, message] => ("", *message),
            _ => continue,
        };
        refs.stashes.push(Stash {
            selector: f[0].to_string(),
            target: f[1].to_string(),
            time: f[2].parse().unwrap_or(0),
            message: message.to_string(),
            base: parents.split_ascii_whitespace().next().map(str::to_string),
        });
    }
    refs
}

/// `ahead 1, behind 2`、`gone` 或空。
fn parse_track(track: &str) -> (u32, u32, bool) {
    let (mut ahead, mut behind) = (0, 0);
    for part in track.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    (ahead, behind, track == "gone")
}

/// 含有这个分支的远程分支里说哪一个，要让人一看就知道「合进去了」：先看当前分支的上游
/// （`current`），再看主干（main、master、develop），再看发布分支（`release/` 开头），都没有
/// 才说第一个。「远程名/HEAD」这样的指针不算。
/// 合并时交给 git 的名字（`full` 是完整引用名）。一般用短名：合并说明里写的就是它（「Merge branch
/// 'feat'」）。git 认短名时先看 `refs/<短名>`，再看标签、本地分支、远程分支；短名会被认成别的引用时
/// 改用完整引用名，不然合并进来的可能是同名的标签。
pub fn merge_rev(short: &str, full: &str, refs: &Refs) -> String {
    let remote = full.starts_with("refs/remotes/");
    let first = short.split('/').next().unwrap_or_default();
    let shadowed = refs.tags.iter().any(|tag| tag.name == short)
        || (remote && refs.branches.iter().any(|branch| branch.name == short))
        // `refs/stash`、`refs/heads/…` 这些排在最前面：叫 stash、heads/x 的分支会被认成它们
        || short == "stash"
        || (short.contains('/') && ["heads", "tags", "remotes", "notes"].contains(&first))
        || short.starts_with('-');
    if shadowed { full } else { short }.to_string()
}

pub fn first_remote_branch<'a>(output: &'a str, current: Option<&str>) -> Option<&'a str> {
    let branches = || {
        output
            .lines()
            .map(str::trim)
            .filter(|line| line.contains('/') && !line.ends_with("/HEAD"))
    };
    let name = |line: &str| {
        line.split_once('/')
            .map_or("", |(_, name)| name)
            .to_string()
    };
    let trunk = |line: &&str| ["main", "master", "develop", "dev"].contains(&name(line).as_str());
    branches()
        .find(|line| Some(*line) == current)
        .or_else(|| branches().find(trunk))
        .or_else(|| branches().find(|line| name(line).starts_with("release/")))
        .or_else(|| branches().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 并入了哪个远程分支_跳过指针() {
        assert_eq!(
            first_remote_branch("origin\norigin/HEAD\norigin/main\n", None),
            Some("origin/main")
        );
        assert_eq!(first_remote_branch("origin/HEAD\n", None), None);
        assert_eq!(
            first_remote_branch("origin/feat/alive\norigin/master\n", None),
            Some("origin/master")
        );
        assert_eq!(
            first_remote_branch("origin/feat/a\norigin/feat/main\n", None),
            Some("origin/feat/a")
        );
        // 主干不叫 main 的仓库：先说当前分支的上游，再说发布分支
        let out = "origin/20250411\norigin/feat/x\norigin/release/1.7.x\norigin/release/2.0\n";
        assert_eq!(
            first_remote_branch(out, Some("origin/release/2.0")),
            Some("origin/release/2.0")
        );
        assert_eq!(
            first_remote_branch(out, Some("origin/other")),
            Some("origin/release/1.7.x")
        );
    }

    /// 只改了最新一条的说明（对象号不变）：版本也变，提交图、历史搜索跟着重读。
    #[test]
    fn 贮藏改名_版本跟着变() {
        let stash = |target: &str, message: &str| Stash {
            selector: "stash@{0}".into(),
            target: target.into(),
            time: 0,
            message: message.into(),
            base: Some("b".into()),
        };
        let old = stash_key(&[stash("1", "On main: a"), stash("2", "On main: b")]);
        let renamed = stash_key(&[stash("1", "On main: c"), stash("2", "On main: b")]);
        assert_ne!(old, renamed);
        assert_eq!(
            old,
            stash_key(&[stash("1", "On main: a"), stash("2", "On main: b")])
        );
        assert_ne!(
            old,
            stash_key(&[stash("2", "On main: b"), stash("1", "On main: a")])
        );
    }

    #[test]
    fn 解析分支远程标签和贮藏() {
        let refs_out = [
            "refs/heads/main\x1faaa\x1f\x1f*\x1forigin/main\x1fahead 1, behind 2",
            "refs/heads/feature/x\x1fbbb\x1f\x1f \x1forigin/feature/x\x1fgone",
            "refs/remotes/origin/HEAD\x1faaa\x1f\x1f \x1f\x1f\x1frefs/remotes/origin/main",
            "refs/remotes/up/stream/HEAD\x1faaa\x1f\x1f \x1f\x1f\x1frefs/remotes/up/stream/dev/x",
            "refs/remotes/origin/main\x1fccc\x1f\x1f \x1f\x1f",
            "refs/tags/v1\x1ftagobj\x1fcommit1\x1f \x1f\x1f",
            "refs/tags/v2\x1fcommit2\x1f\x1f \x1f\x1f",
        ]
        .join("\n");
        let stash_out = "stash@{0}\x1fsss\x1f1700000000\x1fOn main: 试验\0\nstash@{1}\x1fttt\x1f1600000000\x1fWIP on main: abc 说明\0";
        let refs = parse(refs_out.as_bytes(), stash_out.as_bytes());
        assert_eq!(refs.branches.len(), 2);
        let main = &refs.branches[0];
        assert!(main.current);
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (1, 2));
        assert!(refs.branches[1].gone);
        assert_eq!(refs.remotes.len(), 1);
        assert_eq!(refs.remotes[0].name, "origin/main");
        assert_eq!(refs.tags[0].target, "commit1");
        assert_eq!(refs.tags[1].target, "commit2");
        assert_eq!(refs.stashes.len(), 2);
        assert_eq!(refs.stashes[1].selector, "stash@{1}");
        assert_eq!(refs.stashes[0].message, "On main: 试验");
        // 远程名里有 `/` 也认得出
        assert_eq!(
            remote_heads(refs_out.as_bytes()),
            [
                ("origin".to_string(), "main".to_string()),
                ("up/stream".to_string(), "dev/x".to_string())
            ]
        );
    }

    mod merge_rev_tests {
        use super::super::{Branch, Refs, Tag, merge_rev};

        fn branch(name: &str) -> Branch {
            Branch {
                name: name.into(),
                target: String::new(),
                current: false,
                upstream: None,
                ahead: 0,
                behind: 0,
                gone: false,
            }
        }

        #[test]
        fn 合并时短名会认错就用完整引用名() {
            let refs = Refs {
                branches: ["feat", "v1", "origin/main", "stash", "heads/x"]
                    .map(branch)
                    .to_vec(),
                remotes: ["origin/main", "origin/dev"].map(branch).to_vec(),
                tags: vec![Tag {
                    name: "v1".into(),
                    target: String::new(),
                }],
                stashes: Vec::new(),
            };
            let rev = |short: &str, full: &str| merge_rev(short, full, &refs);
            assert_eq!(rev("feat", "refs/heads/feat"), "feat");
            // 有同名的标签：git 先认标签
            assert_eq!(rev("v1", "refs/heads/v1"), "refs/heads/v1");
            // 远程分支和本地分支同名：git 先认本地分支
            let remote = "refs/remotes/origin/main";
            assert_eq!(rev("origin/main", remote), remote);
            assert_eq!(rev("origin/main", "refs/heads/origin/main"), "origin/main");
            assert_eq!(rev("origin/dev", "refs/remotes/origin/dev"), "origin/dev");
            // 排在最前面的 refs/<名字>
            assert_eq!(rev("stash", "refs/heads/stash"), "refs/heads/stash");
            assert_eq!(rev("heads/x", "refs/heads/heads/x"), "refs/heads/heads/x");
        }
    }
}
