//! 来源：各个地址里有什么插件、技能、MCP 服务（名单、认的规则见 [`fr_core::source`]），看插件的介绍、装里面的
//! （见 [`fr_core::library`]）。技能和服务怎么读在 [`finds`]。
//!
//! 插件只从 git 仓库里来：`plugins` 目录里一个目录一个，没有另外的目录文件，各个清单、更新记录就是。
//! 一次取仓库的一个提交，先只要目录结构（`--filter=blob:none`），再一次取齐清单和更新记录；看介绍、装的时候
//! 才取别的内容。都出自这一个提交：读完仓库又变了，看到的、装下来的还是一份。
//!
//! 一份一个目录（`~/.kuai/plugin-library/<源>/<时刻>/`：`git` 是取来的，`note.json` 是哪个提交、什么时候取的、
//! 有哪些插件），取成了才换上，没取成的接着用上次的。一个源没读成不挡别的。
//!
//! 配图在仓库的 `shots` 目录里，和清单一起只取索引，图有人看才取（[`shots`]）。图写得不对的，插件照列。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use fr_core::exec::{Bounds, Ended};
use fr_core::i18n::tr;
use fr_core::library::{
    self, Intro, Item, Listed, Listing, Origin, PLUGINS, SHOTS, Shot, ShotAsk, ShotInfo, Spare,
};
use fr_core::mcp_market;
use fr_core::skills;
use fr_core::source::{self as rules, Items, Kind};
use fr_core::tf;
use fr_plugin::manifest::{Manifest, Os, knows_kind, valid_name};
use fr_plugin::shots::{INDEX, Index};
use serde::{Deserialize, Serialize};

use super::installed::Code;
use super::running::{known_path, missing};
use super::source::{self, Staged, Taken};
use super::{installed, tree};
use crate::private::Stored;
use crate::sync::LockExt as _;

mod finds;
mod shots;
pub use finds::Header;
use shots::Album;

/// 顶替官方的那个源（测试）：git 仓库的目录或地址
const ELSEWHERE: &str = "KUAI_PLUGIN_SOURCE";
/// 用户加的几个源记在哪
const FILE: &str = "plugin-sources.json";
/// 内容多久算旧
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// 没读成的，多久以内不再自己去读
const AGAIN: Duration = Duration::from_secs(300);
/// 取目录结构、取一个文件最多等多久
const READ: Duration = Duration::from_secs(60);
/// 取一个插件最多等多久
const TAKE: Duration = Duration::from_secs(300);
/// 清单、介绍、更新记录最多读多少
const TEXT_MAX: usize = 256 * 1024;
/// 一个源最多列几个
const PLUGINS_MAX: usize = 1000;
/// 各个插件的清单和更新记录加起来最多写这么多到盘上（字节）
const NOTES_MAX: u64 = match cfg!(test) {
    true => 1024 * 1024,
    false => 128 * 1024 * 1024,
};
/// 一条 git 最多读它这么多输出（字节）
const OUT_MAX: usize = 64 * 1024 * 1024;
const NOTE: &str = "note.json";
const README: &str = "README.md";
pub const CHANGES: &str = "CHANGELOG.md";
/// 照存的原样写出来：不管机器上、插件里怎么配，都不换行尾、不过滤器
const ATTRIBUTES: &str = "* -text -filter -ident !working-tree-encoding\n";
/// 取来的提交记在这个分支上
const BRANCH: &str = "refs/heads/main";
/// 官方的源里，要下一版 Kuai 才能用的插件先放在这个分支，发正式版时并进默认分支：预览版看它
const NEXT: &str = "next";

/// 取来的一份。
pub struct Shelf {
    dir: PathBuf,
    note: Note,
    /// 看文件、装插件时还要去取，要带上登录（[`Source::login`]）
    login: Login,
    /// 换下来了：没人用了就删
    old: AtomicBool,
}

/// 地址里拆出来的登录；换了的，取来过的几份跟着换。
type Login = Arc<Mutex<String>>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Note {
    /// 从哪取的
    url: String,
    commit: String,
    /// 什么时候取的（1970 年以来的毫秒数）
    fetched: u64,
    /// 哪一版的 Kuai 读的：别的版本认得的不一样，算旧的
    by: String,
    plugins: Vec<Item>,
    /// 没有同名插件的配图（[`Listing::spare`]）
    #[serde(default)]
    spare: Vec<Spare>,
    #[serde(default)]
    skills: Vec<skills::Listed>,
    #[serde(default)]
    servers: Vec<mcp_market::Listed>,
}

impl Drop for Shelf {
    fn drop(&mut self) {
        if self.old.load(Ordering::Relaxed) {
            tree::remove(&self.dir);
        }
    }
}

/// 一个取来的仓库，和取的时候的登录。
struct Repo<'a> {
    dir: &'a Path,
    url: &'a str,
    login: &'a str,
}

impl Repo<'_> {
    /// 跑一条没有人可以问的 git，回它的标准输出。
    fn git(&self, limit: Duration, args: &[&str]) -> Result<Vec<u8>, String> {
        self.with(limit, args, None)
    }

    /// 同 [`Self::git`]，`stdin` 从标准输入给它。
    fn with(
        &self,
        limit: Duration,
        args: &[&str],
        stdin: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, String> {
        let bounds = Bounds {
            time: limit,
            output: OUT_MAX,
            stop: None,
        };
        match self.run(args, stdin, &[], bounds)? {
            Ended::Done(out, _) => Ok(out),
            _ => Err(tr("内容过大").to_string()),
        }
    }

    /// 跑到 `bounds` 为止。没做成、到时限的报错。
    fn run(
        &self,
        args: &[&str],
        stdin: Option<Vec<u8>>,
        env: &[(&str, &Path)],
        bounds: Bounds,
    ) -> Result<Ended, String> {
        let mut all = source::git_env(self.url, self.login, self.dir);
        // 用户设了 `safe.bareRepository=explicit` 的，不写明目录就不认
        let env = [&[("GIT_DIR", self.dir)][..], env].concat();
        all.extend(
            (env.iter())
                .map(|(name, value)| (name.to_string(), value.to_string_lossy().into_owned())),
        );
        let ended = fr_core::exec::unattended_with(self.dir, args, stdin, &all, bounds);
        match ended.map_err(|err| format!("{err:#}"))? {
            Ended::Done(_, done) if done.code != Some(0) => {
                Err(fr_core::git::explain(&done.stderr))
            }
            Ended::Late => Err(source::late()),
            ended => Ok(ended),
        }
    }

    /// 文件 `id` 的开头，最多 [`TEXT_MAX`]。
    fn head(&self, id: &str) -> Result<Vec<u8>, String> {
        let bounds = Bounds {
            time: READ,
            output: TEXT_MAX,
            stop: None,
        };
        Ok(
            match self.run(&["cat-file", "blob", id], None, &[], bounds)? {
                Ended::Done(out, _) | Ended::Enough(out) => out,
                _ => Vec::new(),
            },
        )
    }

    /// 建一个空的。
    fn init(&self) -> Result<(), String> {
        std::fs::create_dir_all(self.dir).map_err(io)?;
        // 用户的模板里可能有钩子
        self.git(READ, &["init", "--quiet", "--bare", "--template="])?;
        std::fs::create_dir_all(self.dir.join("info")).map_err(io)?;
        std::fs::write(self.dir.join("info/attributes"), ATTRIBUTES).map_err(io)
    }

    /// 取远端的 `what`，只要目录结构；不认 `--filter` 的整个取来。
    fn pull(&self, what: &str) -> Result<(), String> {
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--depth=1",
            "--filter=blob:none",
        ];
        self.git(READ, &[&args[..], &["origin", what]].concat())
            .map(drop)
    }

    /// 取分支 `branch` 现在的提交；空的、没有这个分支的取默认分支。空的仓库是 None。
    fn fetch(&self, branch: &str) -> Result<Option<String>, String> {
        self.git(READ, &["remote", "add", "origin", self.url])?;
        let named = Some(format!("refs/heads/{branch}")).filter(|_| !branch.is_empty());
        for from in named.into_iter().chain(["HEAD".to_string()]) {
            match self.pull(&format!("+{from}:{BRANCH}")) {
                Err(err) if err.contains(&format!("find remote ref {from}")) => {}
                done => {
                    done?;
                    return Ok(Some(line(self.git(READ, &["rev-parse", BRANCH])?)));
                }
            }
        }
        Ok(None)
    }

    /// 找到 `code` 那一份，回它在 git 里的编号。那次提交取不到了的（仓库改写过历史），默认分支上现在的还是
    /// 那一份也行。
    fn find(&self, code: &Code) -> Result<String, String> {
        self.git(READ, &["remote", "add", "origin", self.url])?;
        let tree = |commit: &str| match code.path.as_str() {
            "" => self.git(READ, &["rev-parse", &format!("{commit}^{{tree}}")]),
            path => self.git(READ, &["rev-parse", &format!("{commit}:{path}")]),
        };
        let gone = || tr("插件的来源中已没有该版本").to_string();
        let matches = |found: &String| code.tree.is_empty() || *found == code.tree;
        let failed = match self.pull(&code.commit).and_then(|()| tree(&code.commit)) {
            Ok(found) => return Some(line(found)).filter(matches).ok_or_else(gone),
            Err(err) => err,
        };
        // 连不上的写连不上，不写成没有该版本
        self.pull(&format!("+HEAD:{BRANCH}")).map_err(|_| failed)?;
        let now = tree(BRANCH).map(line).ok();
        now.filter(|found| *found == code.tree).ok_or_else(gone)
    }

    /// 把 `tree` 写进 `into`，超过 `most` 字节的不要。差的内容一次取齐。
    fn write_out(&self, limit: Duration, tree: &str, into: &Path, most: u64) -> Result<(), String> {
        match self.lay(limit, tree, into, &|| tree::over(into, most))? {
            true => Ok(()),
            false => Err(match most {
                tree::COPY_MAX => tree::too_big(),
                _ => tr("插件的清单和更新记录过大").to_string(),
            }),
        }
    }

    /// 把 `tree` 写进 `into`；`big` 说太大了就停下，回 false。
    fn lay(
        &self,
        limit: Duration,
        tree: &str,
        into: &Path,
        big: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        std::fs::create_dir_all(into).map_err(io)?;
        let name = into.file_name().unwrap_or_default().to_string_lossy();
        let index = self.dir.join(format!("index-{name}"));
        let env = [("GIT_WORK_TREE", into), ("GIT_INDEX_FILE", &index)];
        let bounds = Bounds {
            time: limit,
            output: OUT_MAX,
            stop: Some(big),
        };
        let done = self.run(&["read-tree", "--reset", "-u", tree], None, &env, bounds);
        let _ = std::fs::remove_file(&index);
        Ok(matches!(done?, Ended::Done(..)) && !big())
    }

    /// `dir` 里现在的内容在 git 里的编号。
    fn tree_of(&self, dir: &Path) -> Result<String, String> {
        let index = self.dir.join("index-tree");
        let env = [("GIT_WORK_TREE", dir), ("GIT_INDEX_FILE", &index)];
        let run = |args: &[&str]| {
            let bounds = Bounds {
                time: READ,
                output: OUT_MAX,
                stop: None,
            };
            match self.run(args, None, &env, bounds)? {
                Ended::Done(out, _) => Ok(line(out)),
                _ => Err(String::new()),
            }
        };
        run(&["add", "--all", "--force"])?;
        run(&["write-tree"])
    }

    /// 提交 `commit` 里的各个插件，和没有同名插件的配图；`work` 是一个能写的空目录。写得不对的不列，记进日志。
    fn plugins(&self, commit: &str, work: &Path) -> Result<(Vec<Item>, Vec<Spare>), String> {
        let found = self.git(READ, &["ls-tree", "-z", commit, PLUGINS, SHOTS])?;
        let found = entries(&found);
        let top = |name: &str| (found.iter()).find(|one| one.path == name && one.kind == "tree");
        let (Some(top), shots) = (top(PLUGINS), top(SHOTS)) else {
            return Ok(Default::default());
        };
        let all = self.git(READ, &["ls-tree", "-r", "-t", "-z", top.id])?;
        // 目录 → 它的编号、清单、更新记录
        let mut dirs: BTreeMap<&str, [Option<&str>; 3]> = BTreeMap::new();
        for one in entries(&all) {
            let (dir, file) = one.path.split_once('/').unwrap_or((one.path, ""));
            let at = match (one.kind, file) {
                ("tree", "") => 0,
                ("blob", installed::MANIFEST) => 1,
                ("blob", CHANGES) => 2,
                _ => continue,
            };
            // 链接不算文件
            if valid_name(dir) && one.mode != "120000" {
                dirs.entry(dir).or_default()[at] = Some(one.id);
            }
        }
        dirs.retain(|_, [_, manifest, _]| manifest.is_some());
        if dirs.is_empty() {
            return Ok(Default::default());
        }
        if dirs.len() > PLUGINS_MAX {
            let count = dirs.len();
            crate::daemon::log(&format!(
                "Plugin source {} has {count} plugins, listing only {PLUGINS_MAX}",
                self.url
            ));
        }
        // 读不了的当没有配图
        let shots = shots.map(|top| self.git(READ, &["ls-tree", "-r", "-z", top.id]));
        let shots = shots.unwrap_or(Ok(Vec::new())).unwrap_or_else(|err| {
            crate::daemon::log(&format!(
                "Cannot read {SHOTS} in plugin source {}: {err}",
                self.url
            ));
            Vec::new()
        });
        let shots = files_of(&shots);
        let index = |dir: &str| (shots.get(dir)).and_then(|files| files.get(INDEX).copied());
        let spare: Vec<(&str, &str)> = (shots.keys())
            .filter(|dir| valid_name(dir) && !dirs.contains_key(*dir))
            .filter_map(|dir| Some((*dir, index(dir)?)))
            .take(PLUGINS_MAX)
            .collect();
        // 只要这几种文件：另拼一棵树一次取齐。名字是自己编的，仓库里的文件叫什么都不碍事
        let mut tree = Vec::new();
        for (at, (_, id)) in spare.iter().enumerate() {
            tree.extend(format!("100644 blob {id}\tspare-{at}.{SHOTS}\0").bytes());
        }
        for (at, (dir, [_, manifest, changes])) in dirs.iter().take(PLUGINS_MAX).enumerate() {
            for (id, suffix) in [(*manifest, "toml"), (*changes, "md"), (index(dir), SHOTS)] {
                if let Some(id) = id {
                    tree.extend(format!("100644 blob {id}\t{at}.{suffix}\0").bytes());
                }
            }
        }
        let tree = line(self.with(READ, &["mktree", "-z", "--missing"], Some(tree))?);
        self.write_out(READ, &tree, work, NOTES_MAX)?;
        let read = |name: String| tree::read(work, &name, TEXT_MAX as u64);
        let spare = (spare.iter().enumerate())
            .map(|(at, (dir, _))| {
                let text = read(format!("spare-{at}.{SHOTS}")).map_err(io);
                Spare {
                    name: dir.to_string(),
                    source: self.url.to_string(),
                    shots: self.shots(dir, &shots[dir], text),
                }
            })
            .collect();
        let mut items = Vec::new();
        for (at, (dir, [id, _, changes])) in dirs.into_iter().take(PLUGINS_MAX).enumerate() {
            let manifest = read(format!("{at}.toml")).map_err(io);
            match manifest.and_then(|text| Manifest::shelved(dir, &text)) {
                Ok(item) => items.push(Item {
                    path: format!("{PLUGINS}/{dir}"),
                    tree: id.unwrap_or_default().to_string(),
                    updated: (changes.and_then(|_| read(format!("{at}.md")).ok()))
                        .and_then(|text| library::changes(&text).into_iter().next())
                        .map_or(String::new(), |release| release.date),
                    shots: index(dir).map_or(Vec::new(), |_| {
                        let text = read(format!("{at}.{SHOTS}")).map_err(io);
                        self.shots(dir, &shots[dir], text)
                    }),
                    ..item
                }),
                Err(err) => crate::daemon::log(&format!(
                    "Skipping {PLUGINS}/{dir} in plugin source {}: {err}",
                    self.url
                )),
            }
        }
        Ok((items, spare))
    }

    /// 插件 `dir` 的配图：`files` 是它那个目录里的文件，`index` 是索引。写得不对的不列，记进日志。
    fn shots(
        &self,
        dir: &str,
        files: &BTreeMap<&str, &str>,
        index: Result<String, String>,
    ) -> Vec<Shot> {
        let mut wrong = Vec::new();
        let id = |file: &str| files.get(file).map(|id| id.to_string());
        let shots = match index.and_then(|text| Index::parse(&text)) {
            Ok(index) => index.listed(id, &mut wrong),
            Err(err) => {
                wrong.push(format!("{INDEX}: {err}"));
                Vec::new()
            }
        };
        for why in wrong {
            crate::daemon::log(&format!(
                "Skipping a picture in {SHOTS}/{dir} of plugin source {}: {why}",
                self.url
            ));
        }
        shots
    }
}

/// `git ls-tree -r -z` 列的：各个目录里直接放着的文件，和它们的编号。链接不算文件。
fn files_of(out: &[u8]) -> BTreeMap<&str, BTreeMap<&str, &str>> {
    let mut dirs: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
    for one in entries(out) {
        if one.kind == "blob"
            && one.mode != "120000"
            && let Some((dir, file)) = one.path.split_once('/')
            && !file.contains('/')
        {
            dirs.entry(dir).or_default().insert(file, one.id);
        }
    }
    dirs
}

/// `git ls-tree -z` 的一项。
struct Entry<'a> {
    mode: &'a str,
    kind: &'a str,
    id: &'a str,
    path: &'a str,
}

fn entries(out: &[u8]) -> Vec<Entry<'_>> {
    out.split(|&byte| byte == 0)
        .filter_map(|one| {
            let (head, path) = std::str::from_utf8(one).ok()?.split_once('\t')?;
            let mut head = head.split(' ');
            Some(Entry {
                mode: head.next()?,
                kind: head.next()?,
                id: head.next()?,
                path,
            })
        })
        .collect()
}

fn line(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim().to_string()
}

fn io(err: std::io::Error) -> String {
    err.to_string()
}

fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// `version` 这一版的 Kuai 看官方源的哪个分支，空的是默认分支。
fn branch(version: &str) -> &'static str {
    match version.contains('-') {
        true => NEXT,
        false => "",
    }
}

impl Shelf {
    /// 取 `source` 现在的一份，用 `login` 登录。
    fn fetch(source: &Source, login: &Login) -> Result<Shelf, String> {
        let (dir, url) = (&source.dir, source.url.as_str());
        std::fs::create_dir_all(dir).map_err(io)?;
        let staged = Staged::new(dir);
        let mut note = match source.kind {
            Kind::Site => Note {
                skills: finds::site(url, &source.header(login))?,
                ..Note::default()
            },
            Kind::Dir if !Path::new(url).is_dir() => {
                return Err(tf!("目录不存在：{path}", path = url));
            }
            // 不在 git 里的文件夹没有插件，别的当场读
            Kind::Dir if !in_git(Path::new(url)) => Note::default(),
            _ => Shelf::pull(&staged, url, source.branch, login)?,
        };
        note.url = url.to_string();
        note.fetched = fr_core::store::now_ms();
        note.by = version();
        std::fs::create_dir_all(staged.dir()).map_err(io)?;
        let text = serde_json::to_vec(&note).map_err(|err| err.to_string())?;
        std::fs::write(staged.dir().join(NOTE), text).map_err(io)?;
        let dir = dir.join(note.fetched.to_string());
        staged.settle(&dir)?;
        Ok(Shelf {
            dir,
            note,
            login: login.clone(),
            old: AtomicBool::new(false),
        })
    }

    /// 仓库 `url` 的分支 `branch` 现在的提交（见 [`Repo::fetch`]）取到 `staged` 里，读里面有什么。
    fn pull(staged: &Staged, url: &str, branch: &str, login: &Login) -> Result<Note, String> {
        let repo = staged.dir().join("git");
        let kept = login.locked().clone();
        let repo = Repo {
            dir: &repo,
            url,
            login: &kept,
        };
        repo.init()?;
        let commit = repo.fetch(branch)?.unwrap_or_default();
        if commit.is_empty() {
            return Ok(Note::default());
        }
        let work = Staged::new(staged.dir());
        let (plugins, spare) = repo.plugins(&commit, work.dir())?;
        let work = Staged::new(staged.dir());
        let found = repo.finds(&commit, work.dir())?;
        Ok(Note {
            commit,
            plugins,
            spare,
            skills: found.skills,
            servers: found.servers,
            ..Note::default()
        })
    }

    /// 这一份里目录 `path` 的内容，放在 `beside` 里的一边：不用再整个仓库取一遍。
    pub fn take_path(&self, path: &str, beside: &Path) -> Result<Staged, String> {
        let mut staged = Staged::new(beside);
        let commit = &self.note.commit;
        let tree = match path {
            "" => format!("{commit}^{{tree}}"),
            path => format!("{commit}:{path}"),
        };
        self.with(|repo| {
            let tree = line(repo.git(READ, &["rev-parse", &tree])?);
            repo.write_out(TAKE, &tree, staged.dir(), tree::COPY_MAX)
        })
        .map_err(|err| tf!("下载失败：{err}", err))?;
        staged.commit = commit.clone();
        Ok(staged)
    }

    /// 上次取的；没取完整的、不是从 `url` 取的是 None。
    fn open(dir: PathBuf, url: &str, login: &Login) -> Option<Shelf> {
        let text = std::fs::read(dir.join(NOTE)).ok()?;
        let note: Note = serde_json::from_slice(&text).ok()?;
        (note.url == url).then(|| Shelf {
            dir,
            note,
            login: login.clone(),
            old: AtomicBool::new(false),
        })
    }

    fn with<T>(&self, then: impl FnOnce(&Repo) -> T) -> T {
        let login = self.login.locked().clone();
        then(&Repo {
            dir: &self.dir.join("git"),
            url: &self.note.url,
            login: &login,
        })
    }

    pub fn url(&self) -> &str {
        &self.note.url
    }

    /// 什么时候取的（1970 年以来的毫秒数）。
    pub fn fetched(&self) -> u64 {
        self.note.fetched
    }

    pub fn find(&self, name: &str) -> Option<&Item> {
        self.note.plugins.iter().find(|item| item.name == name)
    }

    /// 里面的 `name` 是不是 `tree` 这一份。
    pub fn holds(&self, name: &str, tree: &str) -> bool {
        !tree.is_empty() && self.find(name).is_some_and(|item| item.tree == tree)
    }

    fn fresh(&self) -> bool {
        let age = fr_core::store::now_ms().saturating_sub(self.note.fetched);
        u128::from(age) < FRESH.as_millis() && self.note.by == version()
    }

    /// 取 `item` 的内容，放在 `plugins` 里的一边。
    pub fn take(&self, item: &Item, plugins: &Path) -> Result<Staged, String> {
        if let Some(why) = blocked(item) {
            return Err(why);
        }
        let mut staged = Staged::new(plugins);
        self.with(|repo| repo.write_out(TAKE, &item.tree, staged.dir(), tree::COPY_MAX))
            .map_err(|err| tf!("下载失败：{err}", err))?;
        staged.commit = self.note.commit.clone();
        staged.library = Some(Taken {
            path: item.path.clone(),
            tree: item.tree.clone(),
        });
        Ok(staged)
    }

    /// 插件目录里的一个文件；没有是空的。
    fn file(&self, item: &Item, name: &str) -> Result<String, String> {
        self.with(|repo| {
            let found = repo.git(READ, &["ls-tree", "-z", &item.tree, name])?;
            let found = entries(&found);
            let Some(one) = found.first().filter(|one| one.kind == "blob") else {
                return Ok(String::new());
            };
            let text = repo.head(one.id)?;
            // 截在一个字中间的，那半个不要
            let text = String::from_utf8_lossy(&text);
            Ok(text.trim_end_matches('\u{fffd}').replace("\r\n", "\n"))
        })
    }
}

/// `dir` 里现在的内容在 git 里的编号；`plugins` 是装插件的地方。算不出（没有 git）是空的。
pub fn tree_of(dir: &Path, plugins: &Path) -> String {
    let work = Staged::new(plugins);
    let repo = Repo {
        dir: &work.dir().join("git"),
        url: "",
        login: "",
    };
    let found = repo.init().and_then(|()| repo.tree_of(dir));
    found.unwrap_or_default()
}

/// 照别的主机装着的那一份 `code` 取来，放在 `plugins` 里的一边。
pub fn take_code(code: &Code, login: &str, plugins: &Path) -> Result<Staged, String> {
    // 这几样是别的主机说的
    let id = |text: &str| text.len() >= 40 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let path = code.path.is_empty()
        || (code.path.strip_prefix(PLUGINS))
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(valid_name);
    let tree = id(&code.tree) || (code.path.is_empty() && code.tree.is_empty());
    let known = source::is_git(&code.source) || Path::new(&code.source).is_dir();
    if !(id(&code.commit) && path && tree && known) {
        return Err(tr("插件的来源无效").to_string());
    }
    let work = Staged::new(plugins);
    let repo = Repo {
        dir: &work.dir().join("git"),
        url: &code.source,
        login,
    };
    let mut staged = Staged::new(plugins);
    (repo.init())
        .and_then(|()| repo.find(code))
        .and_then(|tree| repo.write_out(TAKE, &tree, staged.dir(), tree::COPY_MAX))
        .map_err(|err| tf!("下载失败：{err}", err))?;
    staged.commit = code.commit.clone();
    Ok(staged)
}

/// 仓库里的相对路径，空着是整个；出得去的不算。
pub fn inside(path: &str) -> bool {
    let odd = |part: &str| matches!(part, "" | "." | "..") || part.contains([':', '\\']);
    path.is_empty() || !path.split('/').any(odd)
}

/// 仓库 `url` 的提交 `commit` 里的目录 `path`（空着是整个），用 `login` 登录，放在 `beside` 里的一边。
pub fn take_dir(
    (url, login): (&str, &str),
    commit: &str,
    path: &str,
    beside: &Path,
) -> Result<Staged, String> {
    // 这几样是别的主机说的
    let id = commit.len() >= 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    // 测试里从本机的仓库取
    let known = source::is_git(url) || (cfg!(test) && Path::new(url).is_dir());
    if !(id && inside(path) && known) {
        return Err(tr("无法识别此地址").to_string());
    }
    let work = Staged::new(beside);
    let repo = Repo {
        dir: &work.dir().join("git"),
        url,
        login,
    };
    let code = Code {
        source: url.to_string(),
        commit: commit.to_string(),
        path: path.to_string(),
        ..Code::default()
    };
    let mut staged = Staged::new(beside);
    (repo.init())
        .and_then(|()| repo.find(&code))
        .and_then(|tree| repo.write_out(TAKE, &tree, staged.dir(), tree::COPY_MAX))
        .map_err(|err| tf!("下载失败：{err}", err))?;
    staged.commit = commit.to_string();
    Ok(staged)
}

/// 别的主机上从网站 `url` 装的技能 `name`：清单里还是 `digest` 那一份才要。
pub fn take_site(
    (url, header): (&str, &Header),
    name: &str,
    digest: &str,
    beside: &Path,
) -> Result<Staged, String> {
    if !url.starts_with("https://") && !cfg!(test) {
        return Err(tr("无法识别此地址").to_string());
    }
    let list = finds::site(url, header)?;
    let found = list.into_iter().find(|one| one.name == name);
    let artifact = found.and_then(|one| one.artifact);
    match artifact.filter(|one| one.digest == digest) {
        Some(one) => finds::take_artifact(&one, (url, header), beside),
        None => Err(tr("来源中已没有此技能").to_string()),
    }
}

/// 这台主机装不了 `item` 的原因；能装是 None。
pub fn blocked(item: &Item) -> Option<String> {
    if item.protocol < fr_plugin::PROTOCOL {
        return Some(tr("不支持此版本的 Kuai").to_string());
    }
    let known = item.offers.iter().all(|one| knows_kind(&one.kind));
    if item.protocol > fr_plugin::PROTOCOL || !known {
        return Some(tr("需要新版 Kuai").to_string());
    }
    let here = Os::here().id();
    let fits = item.os.is_empty() || item.os.iter().any(|os| os == here);
    (!fits).then(|| tf!("仅支持 {os}", os = item.os_shown()))
}

/// 现在用的一份（还没读成过是 None），和刚才没读成的原因。
pub type Now = (Option<Arc<Shelf>>, String);

/// 名单上记着的几样设置。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Marks {
    /// 请求头的名称，值是 [`Source::login`]
    header: String,
    auto: bool,
    off: bool,
}

/// 一个来源。
pub struct Source {
    url: String,
    kind: Kind,
    official: bool,
    marks: Mutex<Marks>,
    /// 看哪个分支（[`branch`]）；空的是默认分支
    branch: &'static str,
    /// 它的各份放在哪
    dir: PathBuf,
    login: Login,
    now: Mutex<Option<Arc<Shelf>>>,
    /// 上次读：什么时候开始的，没读成的原因
    last: Mutex<Option<(Instant, String)>>,
    /// 一次只读一份
    reading: Mutex<()>,
    /// 取来过的配图
    album: Album,
}

impl Source {
    /// 接着用上次取的，别的（换下来没删完的、取到一半的）删掉。
    /// `official`：是官方的，看它的这个分支。
    fn open(root: &Path, one: &Added, official: Option<&'static str>, login: String) -> Source {
        let url = one.url.as_str();
        let dir = root.join(place(url));
        let login = Arc::new(Mutex::new(login));
        let album = Album::new(&dir);
        let mut newest: Option<Shelf> = None;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let one = entry.path();
            if one == album.dir() {
                continue;
            }
            let Some(shelf) = Shelf::open(one.clone(), url, &login) else {
                tree::remove(&one);
                continue;
            };
            let newer = (newest.as_ref()).is_none_or(|one| one.note.fetched < shelf.note.fetched);
            let old = match newer {
                true => newest.replace(shelf),
                false => Some(shelf),
            };
            if let Some(old) = old {
                old.old.store(true, Ordering::Relaxed);
            }
        }
        album.follow(newest.as_ref());
        Source {
            url: url.to_string(),
            kind: one.kind,
            official: official.is_some(),
            marks: Mutex::new(Marks {
                header: one.header.clone(),
                auto: one.auto,
                off: false,
            }),
            branch: official.unwrap_or_default(),
            dir,
            login,
            now: Mutex::new(newest.map(Arc::new)),
            last: Mutex::default(),
            reading: Mutex::default(),
            album,
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// 里面可能有插件的。
    fn shelves(&self) -> bool {
        matches!(self.kind, Kind::Git | Kind::Dir)
    }

    /// 自动加入新增的技能。
    pub fn auto(&self) -> bool {
        self.marks.locked().auto
    }

    /// 要带的请求头。
    fn header(&self, login: &Login) -> Header {
        let name = self.marks.locked().header.clone();
        match name.is_empty() {
            true => Header::default(),
            false => (name, login.locked().clone()),
        }
    }

    /// 里面的技能和服务。`refresh`：没旧也重新读。搜的时候才问的不在这里（[`Self::ask`]）。
    fn items(&self, refresh: bool) -> Items {
        let (shelf, error) = match self.kind {
            Kind::Dir => self.kept(),
            _ => self.read(refresh),
        };
        if self.kind == Kind::Dir {
            let dir = Path::new(&self.url);
            return match dir.is_dir() {
                true => {
                    let mut items = finds::in_dir(&self.url, dir);
                    fr_core::mcp_market::stamp(&mut items.servers, &self.url);
                    items
                }
                false => Items {
                    error: tf!("目录不存在：{path}", path = self.url),
                    ..Items::default()
                },
            };
        }
        let mut items = Items {
            error,
            ..Items::default()
        };
        if let Some(shelf) = shelf {
            items.skills = shelf.note.skills.clone();
            items.servers = shelf.note.servers.clone();
            fr_core::mcp_market::stamp(&mut items.servers, &self.url);
            items.fetched = shelf.note.fetched;
        }
        items
    }

    /// 用不着再去读的：没旧，或者刚才没读成。上次没读成的，内容没旧也照样写着原因，过一会儿再读。
    fn settled(&self) -> Option<Now> {
        let now = self.now.locked().clone();
        let last = self.last.locked().clone();
        match last.filter(|(_, err)| !err.is_empty()) {
            Some((at, err)) => (at.elapsed() < AGAIN).then_some((now, err)),
            None => (now.as_ref().is_some_and(|shelf| shelf.fresh())).then(|| (now, String::new())),
        }
    }

    /// 手上有的，不去读。
    fn kept(&self) -> Now {
        let now = self.now.locked().clone();
        let last = self.last.locked().clone();
        (now, last.map_or(String::new(), |(_, err)| err))
    }

    /// 旧了的先去读一遍；`refresh` 是没旧也读。
    pub fn read(&self, refresh: bool) -> Now {
        if !refresh && let Some(now) = self.settled() {
            return now;
        }
        let since = Instant::now();
        let _reading = self.reading.locked();
        // 等的时候别人读过一遍了。早就开始读的不算：它读到的可能是变之前的
        let last = self.last.locked().clone();
        if let Some((_, err)) = last.filter(|(at, _)| *at >= since) {
            return (self.now.locked().clone(), err);
        }
        if !refresh && let Some(now) = self.settled() {
            return now;
        }
        let started = Instant::now();
        let err = match Shelf::fetch(self, &self.login) {
            Ok(shelf) => {
                self.put(shelf);
                String::new()
            }
            Err(err) => err,
        };
        *self.last.locked() = Some((started, err.clone()));
        (self.now.locked().clone(), err)
    }

    fn put(&self, shelf: Shelf) {
        self.album.follow(Some(&shelf));
        if let Some(old) = self.now.locked().replace(Arc::new(shelf)) {
            old.old.store(true, Ordering::Relaxed);
        }
    }

    /// 换成用 `login` 登录：读得成才算。
    fn relogin(&self, login: &str) -> Result<(), String> {
        let _reading = self.reading.locked();
        let started = Instant::now();
        let login_now = Login::new(login.to_string().into());
        let mut shelf = Shelf::fetch(self, &login_now)?;
        shelf.login = self.login.clone();
        self.put(shelf);
        *self.login.locked() = login.to_string();
        *self.last.locked() = Some((started, String::new()));
        Ok(())
    }

    /// 不要了：没人用了就删。
    fn close(&self) {
        if let Some(shelf) = self.now.locked().take() {
            shelf.old.store(true, Ordering::Relaxed);
        }
        tree::remove(self.album.dir());
        let _ = std::fs::remove_dir(&self.dir);
    }

    /// 给各端看的。
    fn origin(&self, (shelf, error): &Now) -> Origin {
        Origin {
            url: self.url.clone(),
            official: self.official,
            count: (shelf.as_ref()).map_or(0, |shelf| shelf.note.plugins.len() as u32),
            fetched: shelf.as_ref().map_or(0, |shelf| shelf.note.fetched),
            error: error.clone(),
        }
    }

    fn label(&self) -> String {
        library::label(&self.url, self.official)
    }

    /// 名单上的一行。
    fn row(&self) -> rules::Source {
        let marks = self.marks.locked().clone();
        let (shelf, error) = self.kept();
        let mut row = rules::Source {
            url: self.url.clone(),
            kind: self.kind,
            name: rules::name_of(&self.url, self.kind, self.official),
            builtin: self.official
                || matches!(self.kind, Kind::Market)
                || self.url == rules::REGISTRY,
            off: marks.off,
            auto: marks.auto,
            header: marks.header,
            alone: self.kind == Kind::Dir,
            error,
            ..rules::Source::default()
        };
        if let Some(shelf) = &shelf {
            row.plugins = shelf.note.plugins.len() as u32;
            row.fetched = shelf.note.fetched;
        }
        if !self.kind.asks() {
            let items = match (self.kind, &shelf) {
                (Kind::Dir, _) => self.items(false),
                (_, Some(shelf)) => Items {
                    skills: shelf.note.skills.clone(),
                    servers: shelf.note.servers.clone(),
                    ..Items::default()
                },
                _ => Items::default(),
            };
            row.skills = items.skills.len() as u32;
            row.servers = items.servers.len() as u32;
            if row.error.is_empty() {
                row.error = items.error;
            }
        }
        row
    }
}

/// 在不在 git 仓库里（自己就是，或者在一个仓库下面）。
fn in_git(dir: &Path) -> bool {
    dir.join(".git").exists() || dir.join("HEAD").is_file()
}

/// `url` 的各份放在哪个目录里。
fn place(url: &str) -> String {
    fr_core::repo::digest([library::key(url).as_bytes()])
}

/// 用户加的一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Added {
    url: String,
    /// 什么时候加的（1970 年以来的毫秒数）
    #[serde(default)]
    added: u64,
    #[serde(default)]
    kind: Kind,
    /// 请求头的名称
    #[serde(default, skip_serializing_if = "String::is_empty")]
    header: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    auto: bool,
}

impl Added {
    fn at(url: &str) -> Added {
        Added {
            url: url.to_string(),
            added: fr_core::store::now_ms(),
            ..Added::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    sources: Vec<Added>,
    /// 关着的内置目录
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    off: Vec<String>,
}

/// 用户加的一个，同步用。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    pub url: String,
    pub added: u64,
    pub kind: Kind,
    pub header: String,
    pub auto: bool,
}

/// 内置的两个公开目录。
const OPEN: [(&str, Kind); 2] = [
    (rules::REGISTRY, Kind::Registry),
    (rules::SKILLS_SH, Kind::Market),
];

#[derive(Default)]
pub struct Library {
    /// `~/.kuai/plugin-library`；没设的没有插件库（测试）
    root: Mutex<Option<PathBuf>>,
    file: Mutex<Stored<File>>,
    /// 官方的在前，别的照添加的先后
    sources: Mutex<Vec<Arc<Source>>>,
    /// 一次只加一个
    adding: Mutex<()>,
}

impl Library {
    /// `kuai`：`~/.kuai`。`login`：一个源的登录，没有是空的。
    pub fn load(&self, kuai: &Path, login: &dyn Fn(&str) -> String) {
        let elsewhere = std::env::var(ELSEWHERE).ok().filter(|at| !at.is_empty());
        let official = elsewhere.unwrap_or_else(|| library::OFFICIAL.to_string());
        self.load_from(kuai, &official, login);
    }

    pub fn load_from(&self, kuai: &Path, official: &str, login: &dyn Fn(&str) -> String) {
        self.load_on(kuai, official, branch(&version()), login);
    }

    /// 官方的在 `official`，看它的分支 `on`。
    fn load_on(
        &self,
        kuai: &Path,
        official: &str,
        on: &'static str,
        login: &dyn Fn(&str) -> String,
    ) {
        let root = kuai.join("plugin-library");
        let mut file = Stored::<File>::open(kuai.join(FILE));
        let ours = library::key(official);
        let kept = file.get().clone();
        let off = kept.off;
        let added = (kept.sources.into_iter())
            .filter(|one| library::key(&one.url) != ours)
            .map(|one| (one, None));
        let open = OPEN.map(|(url, kind)| {
            let one = Added {
                kind,
                ..Added::at(url)
            };
            (one, None)
        });
        let first = [(Added::at(official), Some(on))];
        let sources: Vec<Arc<Source>> = (first.into_iter().chain(added).chain(open))
            .map(|(mut one, official)| {
                // 以前记的没写是哪一种
                if one.kind == Kind::Git && Path::new(&one.url).is_dir() {
                    one.kind = Kind::Dir;
                }
                let login = login(&one.url);
                let source = Source::open(&root, &one, official, login);
                source.marks.locked().off = off.contains(&one.url);
                Arc::new(source)
            })
            .collect();
        // 移除了的源留下的
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let dir = entry.path();
            if !sources.iter().any(|one| one.dir == dir) {
                tree::remove(&dir);
            }
        }
        *self.file.locked() = file;
        *self.sources.locked() = sources;
        *self.root.locked() = Some(root);
    }

    fn all(&self) -> Vec<Arc<Source>> {
        self.sources.locked().clone()
    }

    fn at(&self, url: &str) -> Option<Arc<Source>> {
        let key = library::key(url);
        (self.all().into_iter()).find(|one| library::key(&one.url) == key)
    }

    /// `url` 是官方的那个源。
    pub fn official(&self, url: &str) -> bool {
        self.at(url).is_some_and(|one| one.official)
    }

    /// `url` 那个源里现在的 `name` 是不是 `tree` 这一份。照手上有的看，不联网。
    pub fn has(&self, url: &str, name: &str, tree: &str) -> bool {
        let shelf = self.at(url).and_then(|one| one.kept().0);
        shelf.is_some_and(|shelf| shelf.holds(name, tree))
    }

    /// 官方的那个源在这台主机上的地址（测试时顶替的是别处）。
    pub fn official_url(&self) -> String {
        let all = self.all();
        let one = all.iter().find(|one| one.official);
        one.map_or(library::OFFICIAL.to_string(), |one| one.url.clone())
    }

    /// 用户加的几个，和什么时候加的（Unix 毫秒）；此主机的文件夹不在里面。
    pub fn added(&self) -> Result<Vec<Kept>, String> {
        let mut file = self.file.locked();
        file.ready().map_err(|err| format!("{err:#}"))?;
        let sources = file.get().sources.clone();
        drop(file);
        Ok((sources.into_iter())
            .filter(|one| !self.official(&one.url) && one.kind != Kind::Dir)
            .filter(|one| !Path::new(&one.url).is_dir() || cfg!(test))
            .map(|one| Kept {
                url: one.url,
                added: one.added,
                kind: one.kind,
                header: one.header,
                auto: one.auto,
            })
            .collect())
    }

    /// 正在加一个：要联网，最多一分钟。
    pub fn is_adding(&self) -> bool {
        matches!(self.adding.try_lock(), Err(TryLockError::WouldBlock))
    }

    /// 照别的主机加的加上，不去读；加过的换成这个写法、用 `login` 登录。
    pub fn hold(&self, kept: &Kept, login: &str) -> Result<(), String> {
        let _adding = self.adding.locked();
        let root =
            (self.root.locked().clone()).ok_or_else(|| tr("此主机无法安装插件").to_string())?;
        let url = kept.url.as_str();
        let one = Added {
            kind: kept.kind,
            header: kept.header.clone(),
            auto: kept.auto,
            ..Added::at(url)
        };
        if let Some(now) = self.at(url) {
            if self.is_builtin(&now) {
                return Err(tr("已添加过该来源").to_string());
            }
            if now.url == url && now.kind == kept.kind {
                *now.login.locked() = login.to_string();
                let mut marks = now.marks.locked();
                (marks.header, marks.auto) = (one.header.clone(), one.auto);
                drop(marks);
                return self.note(one);
            }
        }
        let source = Arc::new(Source::open(&root, &one, None, login.to_string()));
        self.note(one)?;
        let key = library::key(url);
        let mut sources = self.sources.locked();
        match sources.iter().position(|one| library::key(&one.url) == key) {
            Some(at) => sources[at] = source,
            None => sources.push(source),
        }
        Ok(())
    }

    /// 记到盘上；记过的只换设置，留着什么时候加的。
    fn note(&self, one: Added) -> Result<(), String> {
        let key = library::key(&one.url);
        let noted = self.file.locked().change(|file| {
            match (file.sources.iter_mut()).find(|old| library::key(&old.url) == key) {
                Some(old) => {
                    let added = old.added;
                    *old = Added { added, ..one };
                }
                None => file.sources.push(one),
            }
        });
        noted.map_err(|err| format!("{err:#}"))
    }

    fn is_builtin(&self, one: &Source) -> bool {
        one.official || OPEN.iter().any(|(url, _)| *url == one.url)
    }

    /// `source.list`：官方的在前，自己加的照先后，公开目录在最后。
    pub fn rows(&self, refresh: bool) -> Vec<rules::Source> {
        // 没读过的先读一遍，不然不知道里面有什么
        let all = self.read(refresh, |one| !one.kind.asks());
        let mut rows: Vec<rules::Source> = all.iter().map(|(one, _)| one.row()).collect();
        let asks = self.all().into_iter().filter(|one| one.kind.asks());
        rows.extend(asks.map(|one| one.row()));
        rows
    }

    /// `source.items`：一个来源里的技能、服务。
    pub fn items(&self, ask: &rules::Ask) -> Result<Items, String> {
        let one = self.at(&ask.url).ok_or_else(|| absent(&ask.url))?;
        if one.marks.locked().off {
            return Ok(Items::default());
        }
        let mut items = match one.kind.asks() {
            true => {
                let header = one.header(&one.login);
                finds::ask(one.kind, &one.url, &header, &ask.query, &ask.next)?
            }
            false => one.items(ask.refresh).filter(&ask.query),
        };
        match ask.what {
            rules::What::Skill => items.servers.clear(),
            rules::What::Mcp => items.skills.clear(),
        }
        Ok(items)
    }

    /// `source.set`。
    pub fn set(&self, ask: &rules::Set) -> Result<rules::Source, String> {
        let _adding = self.adding.locked();
        let one = self.at(&ask.url).ok_or_else(|| absent(&ask.url))?;
        if let Some(off) = ask.off {
            if one.official || !self.is_builtin(&one) {
                return Err(tr("仅能关闭公开目录").to_string());
            }
            let noted = self.file.locked().change(|file| {
                file.off.retain(|url| *url != one.url);
                if off {
                    file.off.push(one.url.clone());
                }
            });
            noted.map_err(|err| format!("{err:#}"))?;
            one.marks.locked().off = off;
        }
        if let Some(auto) = ask.auto {
            if self.is_builtin(&one) || one.kind.asks() {
                return Err(tr("此来源不支持自动加入技能").to_string());
            }
            let mut kept = Added {
                kind: one.kind,
                auto,
                ..Added::at(&one.url)
            };
            kept.header = one.marks.locked().header.clone();
            self.note(kept)?;
            one.marks.locked().auto = auto;
        }
        Ok(one.row())
    }

    /// 来源 `url` 里的技能 `name` 取来放在 `beside` 里的一边，和它在里面的哪个目录。没有这个来源、它里面没有的是 None。
    pub fn take_skill(
        &self,
        url: &str,
        name: &str,
        beside: &Path,
    ) -> Option<Result<(Staged, skills::Listed), String>> {
        let one = self
            .at(url)
            .filter(|one| one.kind != Kind::Dir && !one.kind.asks())?;
        let (shelf, _) = one.read(false);
        let shelf = shelf?;
        let found = shelf.note.skills.iter().find(|skill| skill.name == name)?;
        let staged = match &found.artifact {
            Some(artifact) => {
                let header = one.header(&one.login);
                finds::take_artifact(artifact, (&one.url, &header), beside)
            }
            None => shelf.take_path(&found.path, beside),
        };
        Some(staged.map(|staged| (staged, found.clone())))
    }

    /// 名单上的 `url` 怎么登录：git 用的、网站要的请求头。不在名单上的是 None。
    pub fn login(&self, url: &str) -> Option<(String, Header)> {
        let one = self.at(url)?;
        let login = one.login.locked().clone();
        Some((login, one.header(&one.login)))
    }

    /// 来源 `url` 里的 MCP 服务 `id` 现在是哪一版；不在名单上、关着的、没问到的是 None。
    pub fn newest(&self, url: &str, id: &str) -> Option<Vec<fr_core::mcp_market::Listed>> {
        let one = self.at(url).filter(|one| !one.marks.locked().off)?;
        match one.kind {
            Kind::Registry => finds::latest(&one.url, &one.header(&one.login), id),
            _ if one.kind.asks() => None,
            _ => Some(one.items(false).servers),
        }
    }

    /// 名单上的文件夹。
    pub fn folders(&self) -> Vec<String> {
        (self.all().into_iter())
            .filter(|one| one.kind == Kind::Dir)
            .map(|one| one.url.clone())
            .collect()
    }

    /// 开着「自动加入新增的技能」的几个来源里现在有的技能；没读成的是 None。
    pub fn auto(&self) -> Vec<(String, Option<Vec<skills::Listed>>)> {
        let listed = |one: &Source| {
            let items = one.items(false);
            items.error.is_empty().then_some(items.skills)
        };
        (self.all().into_iter())
            .filter(|one| one.auto())
            .map(|one| (one.url.clone(), listed(&one)))
            .collect()
    }

    /// 取 `code` 那一份插件，放在 `plugins` 里的一边：手上读过的那一份里有的从那里取。
    pub fn take(&self, code: &Code, login: &str, plugins: &Path) -> Result<Staged, String> {
        let read = (self.at(&code.source)).and_then(|one| one.now.locked().clone());
        if let Some(shelf) = read.filter(|_| !code.path.is_empty()) {
            let same = |item: &&Item| item.path == code.path && item.tree == code.tree;
            if let Some(item) = shelf.note.plugins.iter().find(same) {
                return shelf.take(item, plugins);
            }
        }
        take_code(code, login, plugins)
    }

    /// 几个源里 `wanted` 的都读一遍（[`Source::read`]），一起读。
    pub fn read(&self, refresh: bool, wanted: impl Fn(&Source) -> bool) -> Vec<(Arc<Source>, Now)> {
        let sources: Vec<Arc<Source>> = (self.all().into_iter())
            .filter(|one| !one.kind.asks() && wanted(one))
            .collect();
        let read: Vec<Now> = std::thread::scope(|scope| {
            let asked: Vec<_> = (sources.iter())
                .map(|one| match one.settled().filter(|_| !refresh) {
                    Some(now) => Err(now),
                    None => Ok(scope.spawn(|| one.read(refresh))),
                })
                .collect();
            let done = asked.into_iter();
            done.map(|one| one.map_or_else(|now| now, |read| read.join().unwrap_or_default()))
                .collect()
        });
        sources.into_iter().zip(read).collect()
    }

    /// 源 `url` 现在的一份：重新读，读不成的不拿上次的充数。没有这个源是 None。
    pub fn latest(&self, url: &str) -> Option<Result<Arc<Shelf>, String>> {
        self.at(url).map(|one| whole(one.read(true)))
    }

    /// `plugin.store.list`，和看的是哪几份。
    pub fn list(&self, ask: &library::ListAsk) -> (Listing, Vec<Arc<Shelf>>) {
        let mut all: Vec<(Arc<Source>, Now)> = match ask.kept {
            true => (self.all().into_iter())
                .filter(|one| one.shelves())
                .map(|one| {
                    let now = one.kept();
                    (one, now)
                })
                .collect(),
            false => self.read(ask.refresh, Source::shelves),
        };
        // 里面只有技能、服务的，不是插件库的事
        all.retain(|(source, (shelf, err))| {
            let some = |shelf: &Arc<Shelf>| !shelf.note.plugins.is_empty();
            source.official || !err.is_empty() || shelf.as_ref().is_none_or(some)
        });
        let path = known_path();
        let plugins = all.iter().flat_map(|(source, (shelf, _))| {
            let items = shelf.iter().flat_map(|shelf| shelf.note.plugins.iter());
            items.map(move |item| (source, item))
        });
        let listing = Listing {
            plugins: (plugins.filter(|(_, item)| item.matches(&ask.query)))
                .map(|(source, item)| Listed {
                    item: item.clone(),
                    source: source.url.clone(),
                    official: source.official,
                    blocked: blocked(item).unwrap_or_default(),
                    missing: missing(item.uses.as_ref(), path.as_deref()),
                })
                .collect(),
            sources: all.iter().map(|(source, now)| source.origin(now)).collect(),
            spare: (all.iter().filter(|(source, _)| source.official))
                .filter_map(|(_, (shelf, _))| Some(shelf.as_ref()?.note.spare.iter().cloned()))
                .flatten()
                .collect(),
        };
        let shelves = all.into_iter().filter_map(|(_, (shelf, _))| shelf);
        (listing, shelves.collect())
    }

    /// 源 `source`（空的照 [`library::choose`] 选）里有 `name` 的那一份。没有的是 None，和说不准的原因：
    /// 有的源一次都没读成过。
    fn find(
        &self,
        source: &str,
        name: &str,
        refresh: bool,
    ) -> Result<(Option<Arc<Shelf>>, String), String> {
        let wanted = match source {
            "" => None,
            url => Some(self.at(url).ok_or_else(|| absent(url))?),
        };
        let all = self.read(refresh, |one| {
            one.shelves() && (wanted.as_ref()).is_none_or(|wanted| std::ptr::eq(&**wanted, one))
        });
        let mut found: Vec<(Origin, Arc<Shelf>)> = (all.iter())
            .filter_map(|(source, now)| {
                let shelf = now.0.clone().filter(|shelf| shelf.find(name).is_some())?;
                Some((source.origin(now), shelf))
            })
            .collect();
        let origins: Vec<&Origin> = found.iter().map(|(origin, _)| origin).collect();
        let picked = library::choose(name, &origins)?.map(|one| one.url.clone());
        let unread = all.iter().find(|(_, (shelf, _))| shelf.is_none());
        let unsure = unread.map_or(String::new(), |(source, (_, err))| {
            let label = source.label();
            tf!("无法读取来源「{label}」：{err}", label, err)
        });
        let at = picked.and_then(|url| found.iter().position(|(origin, _)| origin.url == url));
        Ok((at.map(|at| found.swap_remove(at).1), unsure))
    }

    /// 插件库里 `name` 的介绍；不在里面的是 None。
    pub fn intro(&self, source: &str, name: &str) -> Result<Option<Intro>, String> {
        let (shelf, unsure) = self.find(source, name, false)?;
        let Some((shelf, item)) =
            (shelf.as_ref()).and_then(|shelf| Some((shelf, shelf.find(name)?)))
        else {
            return match unsure.is_empty() {
                true => Ok(None),
                false => Err(unsure),
            };
        };
        let read = |file| shelf.file(item, file);
        Ok(Some(intro_of(read(README)?, &read(CHANGES)?)))
    }

    /// `plugin.store.shot`：手上那一份列着的一张配图，和它的内容。
    pub fn shot(&self, ask: &ShotAsk) -> Result<(ShotInfo, Vec<u8>), String> {
        let one = self.at(&ask.source).ok_or_else(|| absent(&ask.source))?;
        let shelf = one.kept().0;
        let shelf = shelf.ok_or_else(|| tr("未找到该图片").to_string())?;
        one.album.get(&shelf, &ask.id)
    }

    /// 装 `name` 用哪一份：没有的，再去读一遍看看是不是刚加的。没说是哪个源、又有读不到的源时，只有官方的作数：
    /// 读不到的那个里可能也有同名的，不能不声不响装了别处的。
    pub fn holding(&self, source: &str, name: &str) -> Result<Arc<Shelf>, String> {
        let official = self.official_url();
        let sure = |shelf: &Shelf, unsure: &str| {
            !source.is_empty() || unsure.is_empty() || shelf.url() == official
        };
        if let (Some(shelf), unsure) = self.find(source, name, false)?
            && sure(&shelf, &unsure)
        {
            return Ok(shelf);
        }
        let (shelf, unsure) = self.find(source, name, true)?;
        match shelf {
            Some(shelf) if sure(&shelf, &unsure) => Ok(shelf),
            Some(shelf) => Err(tf!(
                "{err}。要从其他来源安装，请指定该来源：{source}",
                err = unsure.trim_end_matches(['。', '.']),
                source = library::spelled(shelf.url())
            )),
            None if unsure.is_empty() => Err(lost(name)),
            None => Err(unsure),
        }
    }

    /// 加一个：`ask.url` 不带登录，`login` 是登录、请求头的值。里面有东西才加；加过的、又给了登录的换成用它登录。
    pub fn add(&self, ask: &rules::Add, login: &str) -> Result<rules::Source, String> {
        let _adding = self.adding.locked();
        let url = library::address(&ask.url);
        if url.is_empty() {
            return Err(tr("未指定地址").to_string());
        }
        let url = match source::is_git(&url) {
            true => url.trim_end_matches('/').to_string(),
            false if Path::new(&url).is_dir() => source::shown(&url),
            false => return Err(tf!("找不到目录 {path}", path = url)),
        };
        if let Some(one) = self.at(&url) {
            if self.is_builtin(&one) || login.is_empty() {
                return Err(tr("已添加过该来源").to_string());
            }
            one.relogin(login)?;
            return Ok(one.row());
        }
        let root =
            (self.root.locked().clone()).ok_or_else(|| tr("此主机无法安装插件").to_string())?;
        let header = match ask.header.is_empty() {
            true => Header::default(),
            false => (ask.header.clone(), login.to_string()),
        };
        let one = Added {
            kind: finds::kind_of(&url, &header),
            header: ask.header.clone(),
            auto: ask.auto,
            ..Added::at(&url)
        };
        let source = Source::open(&root, &one, None, login.to_string());
        let why = match source.kind {
            // 认的时候问过了
            Kind::Registry => String::new(),
            _ => {
                // 没有人拿着了，没加成的才删得干净
                let (shelf, err) = source.read(true);
                drop(shelf);
                let row = source.row();
                match row.plugins + row.skills + row.servers {
                    _ if !err.is_empty() => err,
                    0 => tr("未找到技能、MCP 服务或插件").to_string(),
                    _ => String::new(),
                }
            }
        };
        let why = match why.is_empty() {
            true => self.note(one).err().unwrap_or_default(),
            false => why,
        };
        if !why.is_empty() {
            source.close();
            return Err(why);
        }
        let row = source.row();
        self.sources.locked().push(Arc::new(source));
        Ok(row)
    }

    /// 移除 `url`：从它装的插件留着。
    pub fn remove(&self, url: &str) -> Result<(), String> {
        let _adding = self.adding.locked();
        let one = self.at(url).ok_or_else(|| absent(url))?;
        if self.is_builtin(&one) {
            return Err(tr("内置的来源无法移除").to_string());
        }
        let key = library::key(url);
        (self.file.locked())
            .change(|file| file.sources.retain(|one| library::key(&one.url) != key))
            .map_err(|err| format!("{err:#}"))?;
        (self.sources.locked()).retain(|one| library::key(&one.url) != key);
        one.close();
        Ok(())
    }
}

/// 读成了的那一份；没读成的是原因，不拿上次的充数。
pub fn whole((shelf, err): Now) -> Result<Arc<Shelf>, String> {
    match err.is_empty() {
        true => shelf.ok_or_else(String::new),
        false => Err(err),
    }
}

/// 没有这个来源（没加过，或者移除了）。
pub fn absent(url: &str) -> String {
    tf!("未添加来源「{label}」", label = library::spelled(url))
}

/// 哪个源里也没有。
pub fn lost(name: &str) -> String {
    tf!("插件库中没有「{name}」", name)
}

fn intro_of(readme: String, changes: &str) -> Intro {
    Intro {
        readme,
        changes: library::changes(changes),
    }
}

/// 装着的一份的介绍，读它自己的目录。
pub fn intro_in(dir: &Path) -> Intro {
    let read = |name| tree::read(dir, name, TEXT_MAX as u64).unwrap_or_default();
    intro_of(read(README), &read(CHANGES))
}

#[cfg(test)]
mod tests;
