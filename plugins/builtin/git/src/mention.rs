//! `@` 候选 `mention-git`：照编号、说明、作者找提交，照名字找分支和标签。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fr_plugin::proto::{MentionEntry, MentionList, MentionsListed};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply, Stop};

use crate::git::{self, How};

/// 只在最近这么多次提交里找：再多就赶不上 2 秒了
const COMMITS: &str = "--max-count=5000";
/// 打字时每个字问一次，读过的这么久以内接着用
const FRESH: Duration = Duration::from_secs(5);

type Rows = Vec<Vec<String>>;
/// 哪个目录、问的哪一种
type Key = (String, &'static str);

#[derive(Default)]
pub struct Mention {
    kept: Mutex<HashMap<Key, (Instant, Arc<OnceLock<Rows>>)>>,
}

impl Mention {
    pub fn new() -> Arc<Mention> {
        Arc::default()
    }

    /// 在 `cwd` 里运行 git，一行拆成几栏；刚读过的不再读，正在读的一起等。
    fn recent(&self, cwd: &str, args: &[&'static str]) -> Arc<OnceLock<Rows>> {
        let key = (cwd.to_string(), args[0]);
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|_, (at, _)| at.elapsed() < FRESH);
        let (_, found) = kept
            .entry(key)
            .or_insert_with(|| (Instant::now(), Arc::default()));
        let found = found.clone();
        drop(kept);
        found.get_or_init(|| rows(cwd, args));
        found
    }
}

/// 不是仓库、没有 git 的是空的。
fn rows(cwd: &str, args: &[&str]) -> Rows {
    // 不跟着哪个请求取消：读完的给下一次用
    let asking = Stop::here();
    Stop::default().adopt();
    let said = git::run(Path::new(cwd), args, How::default());
    asking.adopt();
    let said = said.ok().filter(|said| said.ok());
    let split = |line: &str| line.split('\x1f').map(str::to_string).collect();
    said.map_or_else(Rows::new, |said| {
        (said.out.split('\n').filter(|line| !line.is_empty()))
            .map(split)
            .collect()
    })
}

/// 对得上的，`rank` 小的在前，一样的照原来的先后；对不上的 `rank` 是 None。
fn pick(rows: &Rows, limit: usize, rank: impl Fn(&[&str]) -> Option<u8>) -> Vec<Vec<&str>> {
    let rows = rows
        .iter()
        .map(|row| row.iter().map(String::as_str).collect());
    let mut found: Vec<(u8, Vec<&str>)> = rows
        .filter_map(|row: Vec<&str>| Some((rank(&row)?, row)))
        .collect();
    found.sort_by_key(|(at, _)| *at);
    found.truncate(limit);
    found.into_iter().map(|(_, row)| row).collect()
}

fn commits(rows: &Rows, query: &str, limit: usize) -> Vec<MentionEntry> {
    let found = pick(rows, limit, |row| match row {
        [commit, _, subject, author, _] => {
            let has = |text: &str| text.to_lowercase().contains(query);
            let ranks = [commit.starts_with(query), has(subject), has(author)];
            ranks.iter().position(|hit| *hit).map(|at| at as u8)
        }
        _ => None,
    });
    let entry = |row: Vec<&str>| MentionEntry {
        text: format!("{} ({})", row[1], row[2]),
        label: format!("{} {}", row[1], row[2]),
        detail: format!("{}, {}", row[3], row[4]),
    };
    found.into_iter().map(entry).collect()
}

fn refs(rows: &Rows, query: &str, limit: usize) -> Vec<MentionEntry> {
    let found = pick(rows, limit, |row| match row {
        [full, name, _, _] if !full.ends_with("/HEAD") => {
            let at = name.to_lowercase().find(query)?;
            let remote = full.starts_with("refs/remotes/");
            Some(if remote { 2 } else { 0 } + u8::from(at > 0))
        }
        _ => None,
    });
    let entry = |row: Vec<&str>| {
        let detail = [row[2], row[3]].into_iter().filter(|part| !part.is_empty());
        MentionEntry {
            text: row[1].into(),
            label: row[1].into(),
            detail: detail.collect::<Vec<_>>().join(", "),
        }
    };
    found.into_iter().map(entry).collect()
}

impl Agent for Mention {
    fn mention_list(&self, ask: MentionList) -> Reply<MentionsListed> {
        let (cwd, query) = (&ask.cwd, ask.query.to_lowercase());
        if cwd.is_empty() {
            return Ok(MentionsListed::default());
        }
        let limit = ask.limit;
        let items = match ask.mention.as_str() {
            "commit" => {
                // 不用 `--all`：贮藏、注释这些是 git 自己的提交。作者、说明里都不会有 \x1f
                let args = [
                    "log",
                    "--no-show-signature",
                    // 新分支还没提交过的没有 HEAD
                    "--ignore-missing",
                    "--branches",
                    "--tags",
                    "--remotes",
                    COMMITS,
                    "--format=%H%x1f%h%x1f%s%x1f%an%x1f%as",
                    "HEAD",
                    "--",
                ];
                let rows = self.recent(cwd, &args);
                rows.get().map(|rows| commits(rows, &query, limit))
            }
            "ref" => {
                let args = [
                    "for-each-ref",
                    "--sort=-creatordate",
                    "--format=%(refname)%1f%(refname:short)%1f%(creatordate:short)%1f%(subject)",
                    "refs/heads",
                    "refs/tags",
                    "refs/remotes",
                ];
                let rows = self.recent(cwd, &args);
                rows.get().map(|rows| refs(rows, &query, limit))
            }
            _ => return Err(RpcError::unsupported()),
        };
        Ok(MentionsListed {
            items: items.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::Repo;

    #[test]
    fn 提交照编号_说明_作者找_分支和标签照名字找_本地的在前() {
        let repo = Repo::new();
        let git = |args: &[&str]| repo.git(args);
        let dir = repo.dir.to_string_lossy().into_owned();
        let ask = |mention: &str, query: &str, cwd: &str, limit| MentionList {
            mention: mention.into(),
            query: query.into(),
            cwd: cwd.into(),
            limit,
            ..MentionList::default()
        };
        let list = |mention: &str, query: &str| {
            let found = Mention::new().mention_list(ask(mention, query, &dir, 20));
            let found = found.unwrap().items.into_iter();
            found.map(|one| (one.label, one.detail)).collect::<Vec<_>>()
        };
        assert_eq!(list("commit", ""), []);
        assert_eq!(list("ref", ""), []);
        git(&["init", "-q", "-b", "main"]);
        assert_eq!(list("commit", ""), []);
        let commit = |author: &str, about: &str| {
            let author = format!("--author={author} <{author}@example.com>");
            git(&[
                "commit",
                "-q",
                "--allow-empty",
                "--date=2026-12-03T12:00:00",
                &author,
                "-m",
                about,
            ]);
            git(&["rev-parse", "HEAD"])
        };
        let one = commit("fixer", "修复登录");
        commit("dev-a", "Fix 路由");
        let last = commit("dev-b", "发布");
        git(&["branch", "topic/main-2"]);
        git(&["tag", "v1"]);
        git(&["update-ref", "refs/remotes/origin/main", &one]);
        git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);

        let short = &one[..7];
        assert_eq!(
            list("commit", &one[..10]),
            [(format!("{short} 修复登录"), "fixer, 2026-12-03".into())]
        );
        // 说明里有的在前，作者对得上的在后
        let labels =
            |all: Vec<(String, String)>| all.into_iter().map(|one| one.0).collect::<Vec<_>>();
        let found = labels(list("commit", "FIX"));
        assert!(
            found[0].ends_with("Fix 路由") && found[1].ends_with("修复登录"),
            "{found:?}"
        );
        assert_eq!(found.len(), 2);
        // 名字以它开头的在前，远程的在最后；远程的 HEAD 不列
        assert_eq!(
            labels(list("ref", "main")),
            ["main", "topic/main-2", "origin/main"]
        );
        assert_eq!(labels(list("ref", "v")), ["v1"]);
        assert_eq!(labels(list("ref", "head")), [""; 0]);

        let mention = Mention::new();
        let entry = mention
            .mention_list(ask("commit", "", &dir, 1))
            .unwrap()
            .items;
        assert_eq!(entry.len(), 1);
        assert_eq!(entry[0].text, format!("{} (发布)", &last[..7]));
        // git 自己的提交不列；没有分支在上面的 HEAD、还没提交过的分支都照样列
        git(&["notes", "add", "-m", "备注"]);
        git(&["checkout", "-q", "--detach"]);
        let loose = commit("dev-c", "没有分支的");
        assert_eq!(labels(list("commit", "notes")), [""; 0]);
        assert_eq!(
            labels(list("commit", "没有分支")),
            [format!("{} 没有分支的", &loose[..7])]
        );
        git(&["checkout", "-q", "--orphan", "empty"]);
        assert_eq!(list("commit", "").len(), 3);
        // 刚读过的接着用
        git(&["checkout", "-q", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "新的"]);
        let again = mention
            .mention_list(ask("commit", "", &dir, 1))
            .unwrap()
            .items;
        assert_eq!(again, entry);
        assert!(mention.mention_list(ask("nope", "", &dir, 1)).is_err());
        let none = mention.mention_list(ask("commit", "", "", 1)).unwrap();
        assert_eq!(none.items, []);
    }
}
