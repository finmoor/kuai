//! 插件库：读目录、看介绍、装里面的（各端和主机之间的见 [`fr_core::library`]）。
//!
//! 一次取仓库的一个提交，先只要目录结构（`--filter=blob:none`），看哪个文件、装哪个插件时才取它的内容。
//! 目录、介绍、装的东西都出自这一个提交：读完目录仓库又变了，摘要也对得上。
//!
//! 一份一个目录（`~/.kuai/plugin-library/<时刻>/`：`git` 是取来的，`note.json` 是哪个提交、什么时候取的），
//! 取成了才换上，没取成的接着用上次的。

mod generate;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::library::{self, INDEX, Index, Intro, Item, Listed, Listing};
use fr_core::tf;
use fr_plugin::manifest::{Os, knows_kind, valid_name};
use serde::{Deserialize, Serialize};

use super::running::{known_path, missing};
use super::source::{Staged, Taken};
use super::tree;
use crate::sync::LockExt as _;

pub use generate::generate;

/// 从别处读（测试）：git 仓库的目录或地址
const ELSEWHERE: &str = "KUAI_PLUGIN_INDEX";
/// 目录多久算旧
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// 没读成的，多久以内不再自己去读
const AGAIN: Duration = Duration::from_secs(300);
/// 取目录、取一个文件最多等多久
const READ: Duration = Duration::from_secs(60);
/// 取一个插件最多等多久
const TAKE: Duration = Duration::from_secs(300);
/// 介绍、更新记录最多给多少
const INTRO_MAX: usize = 256 * 1024;
const NOTE: &str = "note.json";
const README: &str = "README.md";
pub const CHANGES: &str = "CHANGELOG.md";
/// 照存的原样写出来：不管机器上、插件里怎么配，都不换行尾、不过滤器
const ATTRIBUTES: &str = "* -text -filter -ident !working-tree-encoding\n";

/// 取来的一份。
pub struct Shelf {
    dir: PathBuf,
    note: Note,
    /// 换下来了：没人用了就删
    old: AtomicBool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Note {
    /// 从哪取的
    url: String,
    commit: String,
    /// 什么时候取的（1970 年以来的毫秒数）
    fetched: u64,
    plugins: Vec<Item>,
}

impl Drop for Shelf {
    fn drop(&mut self) {
        if self.old.load(Ordering::Relaxed) {
            tree::remove(&self.dir);
        }
    }
}

/// 跑一条没有人可以问的 git，回它的标准输出。
fn git(
    dir: &Path,
    limit: Duration,
    args: &[&str],
    env: &[(&str, &Path)],
) -> Result<Vec<u8>, String> {
    let env: Vec<(String, String)> = (env.iter())
        .map(|(name, value)| (name.to_string(), value.to_string_lossy().into_owned()))
        .collect();
    let (out, done) = fr_core::exec::unattended(dir, args, limit, &env)
        .map_err(|err| format!("{err:#}"))?
        .ok_or_else(|| tr("git 未在时限内完成").to_string())?;
    match done.code {
        Some(0) => Ok(out),
        _ => Err(fr_core::git::reason(&done.stderr).to_string()),
    }
}

fn line(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim().to_string()
}

fn io(err: std::io::Error) -> String {
    err.to_string()
}

/// 建一个空的仓库。
fn init(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(io)?;
    // 用户的模板里可能有钩子
    git(
        dir,
        READ,
        &["init", "--quiet", "--bare", "--template="],
        &[],
    )?;
    std::fs::create_dir_all(dir.join("info")).map_err(io)?;
    std::fs::write(dir.join("info/attributes"), ATTRIBUTES).map_err(io)
}

/// 把仓库 `repo` 里的 `tree`（`<提交>:<目录>`）写进 `into`。差的内容一次取齐。
fn write_out(repo: &Path, tree: &str, into: &Path) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(io)?;
    let name = into.file_name().unwrap_or_default().to_string_lossy();
    let index = repo.join(format!("index-{name}"));
    let env = [
        ("GIT_DIR", repo),
        ("GIT_WORK_TREE", into),
        ("GIT_INDEX_FILE", &index),
    ];
    let done = git(repo, TAKE, &["read-tree", "--reset", "-u", tree], &env);
    let _ = std::fs::remove_file(&index);
    done.map(drop)
}

impl Shelf {
    /// 取 `url` 现在的一份，放在 `root` 里。
    fn fetch(root: &Path, url: &str) -> Result<Shelf, String> {
        std::fs::create_dir_all(root).map_err(io)?;
        let staged = Staged::new(root);
        let repo = staged.dir().join("git");
        init(&repo)?;
        git(&repo, READ, &["remote", "add", "origin", url], &[])?;
        let branch = format!("refs/heads/{}", library::BRANCH);
        let from = format!("+{branch}:{branch}");
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--depth=1",
            "--filter=blob:none",
            "origin",
            &from,
        ];
        git(&repo, READ, &args, &[])?;
        let commit = line(git(&repo, READ, &["rev-parse", &branch], &[])?);
        let index = git(
            &repo,
            READ,
            &["cat-file", "blob", &format!("{commit}:{INDEX}")],
            &[],
        )?;
        let index: Index = serde_json::from_slice(&index)
            .map_err(|err| tf!("插件库的目录无法识别：{err}", err))?;
        let note = Note {
            url: url.to_string(),
            commit,
            fetched: fr_core::store::now_ms(),
            plugins: (index.plugins.into_iter())
                .filter(|item| valid_name(&item.name))
                .collect(),
        };
        let text = serde_json::to_vec(&note).map_err(|err| err.to_string())?;
        std::fs::write(staged.dir().join(NOTE), text).map_err(io)?;
        let dir = root.join(note.fetched.to_string());
        staged.settle(&dir)?;
        Ok(Shelf {
            dir,
            note,
            old: AtomicBool::new(false),
        })
    }

    /// 上次取的；没取完整的、不是从 `url` 取的是 None。
    fn open(dir: PathBuf, url: &str) -> Option<Shelf> {
        let text = std::fs::read(dir.join(NOTE)).ok()?;
        let note: Note = serde_json::from_slice(&text).ok()?;
        (note.url == url).then(|| Shelf {
            dir,
            note,
            old: AtomicBool::new(false),
        })
    }

    fn repo(&self) -> PathBuf {
        self.dir.join("git")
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

    fn fresh(&self) -> bool {
        let age = fr_core::store::now_ms().saturating_sub(self.note.fetched);
        u128::from(age) < FRESH.as_millis()
    }

    /// 取 `item` 的内容，放在 `plugins` 里的一边。和目录写的对不上的不要。
    pub fn take(&self, item: &Item, plugins: &Path) -> Result<Staged, String> {
        if let Some(why) = blocked(item) {
            return Err(why);
        }
        let mut staged = Staged::new(plugins);
        let tree = format!("{}:{}", self.note.commit, item.path);
        write_out(&self.repo(), &tree, staged.dir()).map_err(|err| tf!("下载失败：{err}", err))?;
        let digest = tree::digest(staged.dir(), true)?;
        if digest != item.digest {
            return Err(tr("下载的内容与插件库的目录不一致").to_string());
        }
        staged.commit = self.note.commit.clone();
        staged.library = Some(Taken {
            path: item.path.clone(),
            digest,
        });
        Ok(staged)
    }

    /// 插件目录里的一个文件；没有是空的。
    fn file(&self, item: &Item, name: &str) -> Result<String, String> {
        let repo = self.repo();
        let tree = format!("{}:{}", self.note.commit, item.path);
        let names = line(git(&repo, READ, &["ls-tree", "--name-only", &tree], &[])?);
        if !names.lines().any(|one| one == name) {
            return Ok(String::new());
        }
        let blob = format!("{tree}/{name}");
        let text = git(&repo, READ, &["cat-file", "blob", &blob], &[])?;
        let text = String::from_utf8_lossy(&text[..text.len().min(INTRO_MAX)]);
        Ok(text.replace("\r\n", "\n"))
    }
}

/// 这台主机装不了 `item` 的原因；能装是 None。
pub fn blocked(item: &Item) -> Option<String> {
    let known = item.offers.iter().all(|one| knows_kind(&one.kind));
    if item.protocol != fr_plugin::PROTOCOL || !known {
        return Some(tr("需要新版 Kuai").to_string());
    }
    let here = Os::here().id();
    let fits = item.os.is_empty() || item.os.iter().any(|os| os == here);
    (!fits).then(|| tf!("仅支持 {os}", os = item.os_shown()))
}

/// 现在用的一份（还没读成过是 None），和刚才没读成的原因。
pub type Now = (Option<Arc<Shelf>>, String);

#[derive(Default)]
pub struct Library {
    /// `~/.kuai/plugin-library` 和从哪取；没设的没有插件库（测试）
    at: Mutex<Option<(PathBuf, String)>>,
    now: Mutex<Option<Arc<Shelf>>>,
    /// 上次读：什么时候开始的，没读成的原因
    last: Mutex<Option<(Instant, String)>>,
    /// 一次只读一份
    reading: Mutex<()>,
}

impl Library {
    /// `kuai`：`~/.kuai`。
    pub fn load(&self, kuai: &Path) {
        let elsewhere = std::env::var(ELSEWHERE).ok().filter(|at| !at.is_empty());
        let url = elsewhere.unwrap_or_else(|| library::REPO.to_string());
        self.load_from(kuai.join("plugin-library"), &url);
    }

    /// 接着用上次取的，别的（换下来没删完的、取到一半的）删掉。
    pub(super) fn load_from(&self, root: PathBuf, url: &str) {
        let mut newest: Option<Shelf> = None;
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let dir = entry.path();
            let Some(shelf) = Shelf::open(dir.clone(), url) else {
                tree::remove(&dir);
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
        *self.now.locked() = newest.map(Arc::new);
        *self.at.locked() = Some((root, url.to_string()));
    }

    /// 用不着再去读的：没旧，或者刚才没读成。
    fn settled(&self) -> Option<Now> {
        let now = self.now.locked().clone();
        if now.as_ref().is_some_and(|shelf| shelf.fresh()) {
            return Some((now, String::new()));
        }
        let last = self.last.locked().clone();
        let failed = last.filter(|(at, err)| !err.is_empty() && at.elapsed() < AGAIN)?;
        Some((now, failed.1))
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
        let Some((root, url)) = self.at.locked().clone() else {
            return (None, tr("此主机无法安装插件").to_string());
        };
        let started = Instant::now();
        let err = match Shelf::fetch(&root, &url) {
            Ok(shelf) => {
                if let Some(old) = self.now.locked().replace(Arc::new(shelf)) {
                    old.old.store(true, Ordering::Relaxed);
                }
                String::new()
            }
            Err(err) => err,
        };
        *self.last.locked() = Some((started, err.clone()));
        (self.now.locked().clone(), err)
    }

    /// `plugin.store.list`
    pub fn list(&self, ask: &library::ListAsk) -> Listing {
        let (shelf, error) = self.read(ask.refresh);
        let items = shelf.iter().flat_map(|shelf| shelf.note.plugins.iter());
        let path = known_path();
        Listing {
            plugins: (items.filter(|item| item.matches(&ask.query)))
                .map(|item| Listed {
                    item: item.clone(),
                    blocked: blocked(item).unwrap_or_default(),
                    missing: missing(item.uses.as_ref(), path.as_deref()),
                })
                .collect(),
            source: (shelf.as_ref()).map_or(String::new(), |shelf| shelf.note.url.clone()),
            fetched: shelf.as_ref().map_or(0, |shelf| shelf.note.fetched),
            error,
        }
    }

    /// 插件库里 `name` 的介绍；不在里面的是 None。
    pub fn intro(&self, name: &str) -> Option<Result<Intro, String>> {
        let (shelf, _) = self.read(false);
        let shelf = shelf?;
        let item = shelf.find(name)?;
        let read = |file| shelf.file(item, file);
        Some(read(README).and_then(|readme| Ok(intro_of(readme, &read(CHANGES)?))))
    }

    /// 装 `name` 用哪一份：目录里没有的，再去读一遍看看是不是刚加的。
    pub fn holding(&self, name: &str) -> Result<Arc<Shelf>, String> {
        let mut now = self.read(false);
        if now
            .0
            .as_ref()
            .is_some_and(|shelf| shelf.find(name).is_none())
        {
            now = self.read(true);
        }
        let shelf = now.0.ok_or(now.1)?;
        match shelf.find(name) {
            Some(_) => Ok(shelf),
            None => Err(tf!("插件库中没有「{name}」", name = name)),
        }
    }
}

fn intro_of(readme: String, changes: &str) -> Intro {
    Intro {
        readme,
        changes: library::changes(changes),
    }
}

/// 装着的一份的介绍，读它自己的目录。
pub fn intro_in(dir: &Path) -> Intro {
    let read = |name| tree::read(dir, name, INTRO_MAX as u64).unwrap_or_default();
    intro_of(read(README), &read(CHANGES))
}

#[cfg(test)]
mod tests;
