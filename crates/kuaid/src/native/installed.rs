//! 另装的插件（`~/.kuai/plugins/<名字>/`）：装、更新、卸，确认过没有，各家程序选了谁。
//!
//! 记在 `~/.kuai/plugins.json`。装上是「未确认」，不运行；启用时确认的是目录现在的内容（整个目录的
//! 摘要），之后任何文件变了都要重新确认。目录里有指到外面的链接的不给确认。每次起它之前先看一眼
//! 目录的样子（[`tree::stamp`]），变了才重算摘要。
//!
//! 开发模式（写插件的人用）：不拷进来，记下的是一个目录，直接运行里面的代码，不用确认；文件变了
//! 下次用到时重起（[`Installed::dev_stamp`]）。
//!
//! 装、更新、卸载都是在旁边备好再改名换上去，做到一半出错、退出的，插件还是原来那样；剩下的半个下次启动
//! 时收拾（[`tidy`]）。
//!
//! 设计见 `docs/design/native-chat/插件框架.md` 2.2、2.7。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fr_core::i18n::tr;
use fr_core::library;
use fr_core::plugins::{Pack, PackFile, State};
use fr_core::span::Span;
use fr_core::tf;
use fr_plugin::manifest::{Manifest, valid_name};
use serde::{Deserialize, Serialize};

use super::library::{Shelf, absent, blocked, lost, tree_of};
use super::safe::Owner;
use super::source::{self, STAGED, Staged};
use super::tree;
use crate::private::Stored;
use crate::sync::LockExt as _;

mod sync;
pub use sync::{Agreed, Code, Noted};

/// 清单文件
pub const MANIFEST: &str = "plugin.toml";
/// 清单最大多少
const MANIFEST_MAX: u64 = 256 * 1024;
/// 打成一份（装到其他主机）最多这么大
const PACK_MAX: u64 = 64 * 1024 * 1024;
/// 换下来的、卸掉的先改成这样开头的名字，再慢慢删
const GONE: &str = ".gone-";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// 从哪装的：目录或 git 地址（里面的登录另存，见 [`source::split_login`]）
    #[serde(default)]
    source: String,
    /// 从哪台主机复制来的（[`Installed::import`]）：`source` 是那台说的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    from: String,
    /// 复制来的：和来源里的核对过，是一样的（或者又从那里更新过）
    #[serde(default, skip_serializing_if = "is_false")]
    proven: bool,
    /// git 装的：取下来的是哪个提交
    #[serde(default, skip_serializing_if = "String::is_empty")]
    commit: String,
    /// 从插件源装的（[`super::library`]）：`source` 是那个源，这是在仓库里的哪个目录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    path: String,
    /// 从插件源装的：那个目录在 git 里的编号。和仓库里现在的不一样就是有新版
    #[serde(default, skip_serializing_if = "String::is_empty")]
    taken: String,
    /// 什么时候装的（1970 年以来的毫秒数）：自动选择时先装的在前
    #[serde(default)]
    added: u64,
    /// 确认时整个目录的摘要；没确认过是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    confirmed: String,
    /// 确认过的是哪一份：装上新版、还没确认时，还是原来那一份
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agreed: Option<Agreed>,
    /// 上次算摘要时目录的样子（[`tree::stamp`]）和算出来的：样子没变的，重启以后也不用重算
    #[serde(default, skip_serializing_if = "String::is_empty")]
    stamp: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    digest: String,
    #[serde(default)]
    enabled: bool,
    /// 开发模式：直接运行这个目录里的代码（完整路径）；不是开发模式是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    dev: String,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl Entry {
    /// 和 `other` 是同一次装的、同一次更新的。
    fn same(&self, other: &Entry) -> bool {
        let key = |one: &Entry| {
            let from = (one.source.clone(), one.path.clone(), one.added);
            (from, one.commit.clone(), one.taken.clone())
        };
        key(self) == key(other)
    }

    /// 它存的保密项归谁。复制来的，来源是对方说的，连同从哪台主机来的一起认。
    fn owner(&self, name: &str) -> Owner {
        match self.from.is_empty() {
            true => Owner::new(name, &self.source),
            false => Owner::new(name, &format!("{}\n{}", self.from, self.source)),
        }
    }
}

/// 一家程序选了谁。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    /// 整家指定的插件；空的是自动
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub all: String,
    /// 单个组另选的（组的编号 → 插件）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, String>,
}

impl Picked {
    fn empty(&self) -> bool {
        self.all.is_empty() && self.groups.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    plugins: BTreeMap<String, Entry>,
    #[serde(default)]
    picks: BTreeMap<String, Picked>,
    /// 某种后缀的文件指定由谁打开：后缀 → `插件/编号`
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    openers: BTreeMap<String, String>,
    /// 随 Kuai 提供的插件里在这台上停用了的
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    off: BTreeSet<String>,
    /// 用在哪几台主机上，各台共用；没写的是所有主机。这台上启用没启用（[`Entry::enabled`]、`off`）跟着它
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    spans: BTreeMap<String, Span>,
}

/// 装着的一个。
#[derive(Debug, Clone)]
pub struct Found {
    /// 目录的名字，也是插件的名字
    pub name: String,
    pub dir: PathBuf,
    /// 清单；读不了的是原因
    pub manifest: Result<Manifest, String>,
    pub state: State,
    /// [`State::Broken`] 的原因
    pub note: String,
    pub source: String,
    /// 从插件源装的
    pub store: bool,
    /// 从哪台主机复制来的
    pub from: String,
    /// 确实是 `source` 里的，不只是复制来的那台主机这样说
    pub proven: bool,
    pub owner: Owner,
    /// 目录现在的摘要（算不出是空的）
    pub digest: String,
    pub added: u64,
    /// 开发模式
    pub dev: bool,
    /// 来源里有新版（[`Installed::check_updates`] 看到的）：插件库的是新的版本，git 的是新提交的短号
    pub newer: Option<String>,
    /// 上次看有没有新版时来源访问不了
    pub unchecked: bool,
}

/// 名字 → 有没有和它撞上的（随 Kuai 提供的）。
pub type Taken<'a> = &'a dyn Fn(&str) -> bool;
/// 插件的名字 → 它来源的登录（没有是空的）。
pub type Logins<'a> = &'a dyn Fn(&str) -> String;
/// 插件源（地址）现在的一份：读不到的是原因，没有这个源的是 None。
pub type Shelved<'a> = &'a dyn Fn(&str) -> Option<Result<Arc<Shelf>, String>>;

#[derive(Default)]
pub struct Installed {
    /// `~/.kuai`；没设的没有另装的（测试）
    root: Mutex<Option<PathBuf>>,
    /// 这台的机器标识
    me: OnceLock<String>,
    file: Mutex<Stored<File>>,
    /// 算过的摘要：名字 → 当时目录的样子、摘要
    digests: Mutex<BTreeMap<String, (String, String)>>,
    updates: Mutex<Updates>,
}

/// 看各个来源的结果。
#[derive(Default)]
struct Updates {
    /// 有新版的：名字 → 新的版本、新提交的短号（目录装的是空的）；来源访问不了的是 None
    found: BTreeMap<String, Option<String>>,
    /// 插件源装的，照的是那个源什么时候取的一份（[`Shelf::fetched`]）。更早的不再算数
    shelves: BTreeMap<String, u64>,
}

impl Updates {
    /// `source` 的这一份比看过的旧。
    fn past(&self, source: &str, fetched: u64) -> bool {
        (self.shelves.get(source)).is_some_and(|seen| fetched < *seen)
    }
}

fn text(err: anyhow::Error) -> String {
    format!("{err:#}")
}

impl Installed {
    /// 从 `root`（`~/.kuai`）读记下的，之后的改动写回去；上次没做完的收拾掉。
    pub fn load(&self, root: PathBuf) {
        *self.file.locked() = Stored::open(root.join("plugins.json"));
        tidy(&root.join("plugins"));
        *self.root.locked() = Some(root);
    }

    /// 以前连着地址记下的登录拆出来：谁的、是什么。地址里不留。
    pub fn take_logins(&self) -> Vec<(Owner, String)> {
        let mut file = self.file.locked();
        let mut taken = Vec::new();
        let split: BTreeMap<String, String> = (file.get().plugins.iter())
            .map(|(name, entry)| (name, source::split_login(&entry.source)))
            .filter(|(_, (_, login))| !login.is_empty())
            .map(|(name, (source, login))| {
                taken.push((Owner::new(name, &source), login));
                (name.clone(), source)
            })
            .collect();
        if !split.is_empty() {
            file.apply(|file| {
                for (name, source) in split {
                    if let Some(entry) = file.plugins.get_mut(&name) {
                        entry.source = source;
                    }
                }
            });
        }
        taken
    }

    /// `~/.kuai`。
    fn root(&self) -> Result<PathBuf, String> {
        (self.root.locked().clone()).ok_or_else(|| tr("此主机无法安装插件").to_string())
    }

    /// 装插件的目录：`~/.kuai/plugins`。
    fn plugins_dir(&self) -> Result<PathBuf, String> {
        Ok(self.root()?.join("plugins"))
    }

    /// 同 [`Self::plugins_dir`]，没有就建。
    pub fn made_dir(&self) -> Result<PathBuf, String> {
        let dir = self.plugins_dir()?;
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        Ok(dir)
    }

    /// 给插件放自己数据的目录：`~/.kuai/plugin-data/<名字>`。
    pub fn data_dir(&self, name: &str) -> Option<PathBuf> {
        Some(self.root().ok()?.join("plugin-data").join(name))
    }

    /// 它存的数据占多少字节；数据目录还没有、是空的（起它的时候就建好了）是 None。
    pub fn data_size(&self, name: &str) -> Option<u64> {
        tree::size(&self.data_dir(name).filter(|dir| dir.is_dir())?)
    }

    fn entry(&self, name: &str) -> Option<Entry> {
        self.file.locked().get().plugins.get(name).cloned()
    }

    /// 它的保密项归谁（没记着它也有）。
    pub fn owner(&self, name: &str) -> Owner {
        self.entry(name).unwrap_or_default().owner(name)
    }

    /// 装着的从哪几个插件源来（[`library::key`]）。
    pub fn shelves(&self) -> BTreeSet<String> {
        let mut file = self.file.locked();
        let entries = file.get().plugins.values();
        (entries.filter(|entry| entry.dev.is_empty() && !entry.path.is_empty()))
            .map(|entry| library::key(&entry.source))
            .collect()
    }

    /// 单独从 `source` 装来的那个。
    pub fn from_source(&self, source: &str) -> Option<String> {
        let mut file = self.file.locked();
        let ours =
            |entry: &Entry| entry.dev.is_empty() && entry.path.is_empty() && entry.source == source;
        let found = (file.get().plugins.iter()).find(|(_, entry)| ours(entry));
        found.map(|(name, _)| name.clone())
    }

    /// git 地址 `source` 现在的提交，用 `login` 登录。
    pub fn remote_head(&self, source: &str, login: &str) -> Result<String, String> {
        source::remote_head(source, login, &self.plugins_dir()?)
    }

    /// 开发模式的插件：目录现在的样子（[`tree::watched`]）。不是开发模式的是 None。
    pub fn dev_stamp(&self, name: &str) -> Option<String> {
        let dir = self.entry(name)?.dev;
        (!dir.is_empty()).then(|| tree::watched(Path::new(&dir)))
    }

    /// 装着的各个，先装的在前。
    pub fn all(&self) -> Vec<Found> {
        let Ok(dir) = self.plugins_dir() else {
            return Vec::new();
        };
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            // 装到一半的、换下来的
            .filter(|name| !name.starts_with('.'))
            .collect();
        // 开发模式的不在这个目录里
        for (name, entry) in &self.file.locked().get().plugins {
            if !entry.dev.is_empty() && !names.contains(name) {
                names.push(name.clone());
            }
        }
        names.sort();
        let mut found: Vec<Found> = names.iter().map(|name| self.look(&dir, name)).collect();
        found.sort_by(|a, b| a.added.cmp(&b.added).then_with(|| a.name.cmp(&b.name)));
        found
    }

    /// 装着的一个；没有是 None。
    pub fn one(&self, name: &str) -> Option<Found> {
        let dir = self.plugins_dir().ok()?;
        let dev = self.entry(name).is_some_and(|entry| !entry.dev.is_empty());
        (valid_name(name) && (dev || dir.join(name).is_dir())).then(|| self.look(&dir, name))
    }

    fn look(&self, plugins: &Path, name: &str) -> Found {
        let entry = self.entry(name).unwrap_or_default();
        if !entry.dev.is_empty() {
            return look_dev(name, entry);
        }
        let dir = plugins.join(name);
        let manifest = read_manifest(&dir).and_then(|manifest| match manifest.name == name {
            true => Ok(manifest),
            false => Err(tf!(
                "清单中的名称（{manifest}）与目录名不一致",
                manifest = manifest.name.as_str()
            )),
        });
        let digest = self.digest(name, &dir);
        let kept = |digest: &str| {
            *digest == entry.confirmed || self.confirmed_before(name, &dir, &entry, digest)
        };
        let (state, note) = match (&manifest, &digest) {
            (Err(err), _) | (_, Err(err)) => (State::Broken, err.clone()),
            (Ok(manifest), _) if !manifest.runnable() => {
                (State::Broken, tr("清单未写明如何运行（run）").to_string())
            }
            (Ok(_), Ok(_)) if entry.confirmed.is_empty() => (State::Unconfirmed, String::new()),
            (Ok(_), Ok(digest)) if !kept(digest) => (State::Changed, String::new()),
            (Ok(_), Ok(_)) if !entry.enabled => (State::Disabled, String::new()),
            (Ok(_), Ok(_)) => (State::Enabled, String::new()),
        };
        let update = self.updates.locked().found.get(name).cloned();
        Found {
            name: name.to_string(),
            dir,
            manifest,
            state,
            note,
            owner: entry.owner(name),
            source: entry.source,
            store: !entry.path.is_empty(),
            proven: entry.from.is_empty() || entry.proven,
            from: entry.from,
            digest: digest.unwrap_or_default(),
            added: entry.added,
            dev: false,
            unchecked: update == Some(None),
            newer: update.flatten(),
        }
    }

    /// 2.24 确认过、之后没变的：那时的摘要算法不一样，改记成现在的 `digest`。
    fn confirmed_before(&self, name: &str, dir: &Path, entry: &Entry, digest: &str) -> bool {
        // 那时不记摘要
        let old = entry.digest.is_empty()
            && tree::digest_before(dir).is_ok_and(|before| before == entry.confirmed);
        if old {
            self.file.locked().apply(|file| {
                if let Some(entry) = file.plugins.get_mut(name) {
                    entry.confirmed = digest.to_string();
                }
            });
        }
        old
    }

    /// 目录现在的摘要。目录的样子没变的用上次算的（重启以前算的也行）。
    fn digest(&self, name: &str, dir: &Path) -> Result<String, String> {
        let now = tree::stamp(dir)?;
        if let Some((at, digest)) = self.digests.locked().get(name)
            && *at == now
        {
            return Ok(digest.clone());
        }
        let entry = self.entry(name);
        let kept = (entry.as_ref())
            .filter(|entry| entry.stamp == now && !entry.digest.is_empty())
            .map(|entry| entry.digest.clone());
        let digest = match kept {
            Some(digest) => digest,
            None => {
                let digest = tree::digest(dir, true)?;
                if entry.is_some() {
                    self.file.locked().apply(|file| {
                        if let Some(entry) = file.plugins.get_mut(name) {
                            entry.stamp = now.clone();
                            entry.digest = digest.clone();
                        }
                    });
                }
                digest
            }
        };
        (self.digests.locked()).insert(name.to_string(), (now, digest.clone()));
        Ok(digest)
    }

    /// 起它之前：还是确认过的那一份吗。
    pub fn usable(&self, name: &str) -> Result<(), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        match found.state {
            State::Enabled => Ok(()),
            State::Broken => Err(found.note),
            other => Err(tf!(
                "插件「{name}」{state}",
                name = name,
                state = other.label()
            )),
        }
    }

    /// 装一个：`source` 是主机上的目录或 git 地址，`login` 是地址的登录。装上是未确认的。回它的名字。
    pub fn add(&self, source: &str, login: &str, taken: Taken) -> Result<String, String> {
        let source = source.trim();
        if source.is_empty() {
            return Err(tr("未指定来源").to_string());
        }
        let plugins = self.made_dir()?;
        let staged = source::fetch(source, login, &plugins)?;
        let entry = Entry {
            source: source::shown(source),
            commit: staged.commit.clone(),
            ..Entry::default()
        };
        self.place(&plugins, staged, entry, taken)
    }

    /// 装插件源的 `shelf` 这一份里的 `name`。装上是未确认的。
    pub fn add_shelved(&self, name: &str, shelf: &Shelf, taken: Taken) -> Result<(), String> {
        let item = shelf.find(name).ok_or_else(|| lost(name))?;
        let plugins = self.made_dir()?;
        // 装着了的不用先取下来
        self.vacant(&mut self.file.locked(), &plugins, name)?;
        let staged = shelf.take(item, &plugins)?;
        let entry = Entry {
            source: shelf.url().to_string(),
            commit: staged.commit.clone(),
            path: item.path.clone(),
            taken: item.tree.clone(),
            ..Entry::default()
        };
        self.place(&plugins, staged, entry, taken).map(drop)
    }

    /// 还没装着、没关联着叫 `name` 的。
    fn vacant(&self, file: &mut Stored<File>, plugins: &Path, name: &str) -> Result<(), String> {
        // 开发模式关联着同名的
        if (file.get().plugins.get(name)).is_some_and(|entry| !entry.dev.is_empty()) {
            return Err(tf!("插件「{name}」已安装，请先卸载", name = name));
        }
        match plugins.join(name).exists() {
            true => Err(tf!(
                "插件「{name}」已安装。更新请运行 kuai plugin update {name}",
                name = name
            )),
            false => Ok(()),
        }
    }

    /// 取来的一份照清单里的名字挪到位、记下。
    fn place(
        &self,
        plugins: &Path,
        staged: Staged,
        entry: Entry,
        taken: Taken,
    ) -> Result<String, String> {
        let name = runnable(staged.dir())?.name;
        if taken(&name) {
            return Err(tf!(
                "插件「{name}」与随 Kuai 提供的插件同名，无法安装",
                name = name.as_str()
            ));
        }
        let target = plugins.join(&name);
        // 从这里到记下都持着：两处一起装同一个的，后来的看得到
        let mut file = self.file.locked();
        self.vacant(&mut file, plugins, &name)?;
        staged.settle(&target)?;
        let entry = Entry {
            added: fr_core::store::now_ms(),
            ..entry
        };
        let noted = file.change(|file| {
            file.plugins.insert(name.clone(), entry);
        });
        if let Err(err) = noted {
            // 没记下从哪来的更新不了：不留
            tree::remove(&target);
            return Err(text(err));
        }
        self.digests.locked().remove(&name);
        Ok(name)
    }

    /// 把一个插件打成一份：清单和各个文件的内容（`.git` 不带）。目录里有链接的不打。
    pub fn export(&self, name: &str) -> Result<(Pack, Vec<u8>), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        let entry = self.entry(name).unwrap_or_default();
        let (mut files, mut bytes) = (Vec::new(), Vec::new());
        for item in tree::walk(&found.dir, false)? {
            if item.kind != tree::Kind::File {
                return Err(tf!(
                    "目录中有链接或特殊文件，无法复制：{path}",
                    path = item.relative.as_str()
                ));
            }
            let size = std::fs::metadata(&item.path).map_or(0, |meta| meta.len());
            if bytes.len() as u64 + size > PACK_MAX {
                return Err(tr("插件超过 64 MB，无法复制").to_string());
            }
            let content = std::fs::read(&item.path).map_err(|err| err.to_string())?;
            files.push(PackFile {
                path: item.relative,
                len: content.len() as u64,
                exec: tree::executable(&item.path),
            });
            bytes.extend_from_slice(&content);
        }
        // 目录装的：来源是这台主机上的路径，带过去没有用
        let git = source::is_git(&entry.source);
        let pack = Pack {
            name: name.to_string(),
            from: String::new(),
            source: git.then_some(entry.source).unwrap_or_default(),
            commit: git.then_some(entry.commit).unwrap_or_default(),
            path: git.then_some(entry.path).unwrap_or_default(),
            tree: git.then_some(entry.taken).unwrap_or_default(),
            files,
        };
        Ok((pack, bytes))
    }

    /// 装一份打好的（[`Self::export`]）。装上是未确认的。回它的名字。`has`：手上的插件源（地址）里有没有叫
    /// 这个名字的这一份（git 编号）。
    pub fn import(
        &self,
        pack: &Pack,
        bytes: &[u8],
        taken: Taken,
        has: &dyn Fn(&str, &str, &str) -> bool,
    ) -> Result<String, String> {
        let total = (pack.files.iter()).try_fold(0u64, |sum, file| sum.checked_add(file.len));
        if total != Some(bytes.len() as u64) || bytes.len() as u64 > PACK_MAX {
            return Err(tr("收到的插件内容不完整").to_string());
        }
        let plugins = self.made_dir()?;
        let staged = Staged::new(&plugins);
        let mut rest = bytes;
        for file in &pack.files {
            // 只往这个目录里面写
            let inside = !file.path.contains(['\\', ':'])
                && (file.path.split('/')).all(|part| !["", ".", "..", ".git"].contains(&part));
            if !inside {
                return Err(tf!("文件路径无效：{path}", path = file.path.as_str()));
            }
            let target = staged.dir().join(&file.path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
            }
            let (content, left) = rest.split_at(file.len as usize);
            std::fs::write(&target, content).map_err(|err| err.to_string())?;
            if file.exec {
                tree::set_executable(&target);
            }
            rest = left;
        }
        // 来源是对方说的：地址里不该有登录，有的话不要
        let (source, _) = source::split_login(&pack.source);
        let git = source::is_git(&source);
        // 哪一份也是对方说的：照内容算
        let tree = match git && !pack.path.is_empty() {
            true => tree_of(staged.dir(), &plugins),
            false => String::new(),
        };
        let entry = Entry {
            proven: has(&source, &pack.name, &tree),
            source: git.then_some(source).unwrap_or_default(),
            from: match pack.from.trim() {
                "" => tr("其他主机").to_string(),
                from => from.chars().take(100).collect(),
            },
            commit: pack.commit.clone(),
            path: git.then(|| pack.path.clone()).unwrap_or_default(),
            taken: tree,
            ..Entry::default()
        };
        self.place(&plugins, staged, entry, taken)
    }

    /// 看各个另装的插件的来源里有没有新版，记下来（[`Found::newer`]）：插件源装的比仓库里现在的，git 装的
    /// 问远端现在的提交，目录装的比目录现在的内容。来源访问不了的记成没看成（[`Found::unchecked`]），插件源
    /// 移除了的不看。结果和上次不一样返回 true。
    pub fn check_updates(&self, logins: Logins, shelved: Shelved) -> bool {
        let Ok(plugins) = self.plugins_dir() else {
            return false;
        };
        let entries: Vec<(String, Entry)> = (self.file.locked().get().plugins.iter())
            .filter(|(_, entry)| entry.dev.is_empty() && !entry.source.is_empty())
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        let mut found = BTreeMap::new();
        let mut fetched = BTreeMap::new();
        for (name, entry) in &entries {
            let newer = match source::is_git(&entry.source) {
                _ if !entry.path.is_empty() => match shelved(&entry.source) {
                    None => continue,
                    Some(shelf) => shelf.map(|shelf| {
                        fetched.insert(library::key(&entry.source), shelf.fetched());
                        self.newer_on(&shelf, name, entry)
                    }),
                },
                true => self.remote_head(&entry.source, &logins(name)).map(|head| {
                    (!entry.commit.is_empty() && head != entry.commit)
                        .then(|| head.chars().take(7).collect::<String>())
                }),
                false => tree::digest(Path::new(&entry.source), false).and_then(|theirs| {
                    let ours = self.digest(name, &plugins.join(name))?;
                    Ok((theirs != ours).then(String::new))
                }),
            };
            match newer {
                Ok(None) => {}
                Ok(newer) => drop(found.insert(name.clone(), newer)),
                Err(err) => {
                    crate::daemon::log(&format!("Update check failed for plugin {name}: {err}"));
                    found.insert(name.clone(), None);
                }
            }
        }
        let now = self.file.locked().get().plugins.clone();
        let mut updates = self.updates.locked();
        // 看的时候更新过、重装过的，别人照更新的一份看过的：留着现在的
        let kept = |name: &String| {
            let Some((_, then)) = entries.iter().find(|(one, _)| one == name) else {
                return true;
            };
            let source = library::key(&then.source);
            let old = (fetched.get(&source)).is_some_and(|at| updates.past(&source, *at));
            !(now.get(name)).is_some_and(|now| now.same(then)) || old && !then.path.is_empty()
        };
        found.retain(|name, _| !kept(name));
        let left = updates.found.iter().filter(|(name, _)| kept(name));
        found.extend(left.map(|(name, newer)| (name.clone(), newer.clone())));
        let changed = updates.found != found;
        updates.found = found;
        for (source, at) in fetched {
            if !updates.past(&source, at) {
                updates.shelves.insert(source, at);
            }
        }
        changed
    }

    /// 插件源里 `name` 的新版：[`Found::newer`]。
    fn newer_on(&self, shelf: &Shelf, name: &str, entry: &Entry) -> Option<String> {
        // 源里没有了的、这台主机装不了的不提
        let item = (shelf.find(name))
            .filter(|item| item.tree != entry.taken && blocked(item).is_none())?;
        let ours = self.one(name).and_then(|found| found.manifest.ok());
        // 版本没变、内容变了的，写版本反而看不懂
        let same = ours.is_some_and(|ours| ours.version == item.version);
        Some(match same {
            true => String::new(),
            false => item.version.clone(),
        })
    }

    /// 一个插件源读回来了：从它装的照着看一遍，不等下次检查更新。
    pub fn check_shelf(&self, shelf: &Shelf) {
        let source = library::key(shelf.url());
        let entries: Vec<(String, Entry)> = (self.file.locked().get().plugins.iter())
            .filter(|(_, entry)| entry.dev.is_empty() && !entry.path.is_empty())
            .filter(|(_, entry)| library::key(&entry.source) == source)
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        let seen: Vec<(String, Option<String>)> = entries
            .into_iter()
            .map(|(name, entry)| {
                let newer = self.newer_on(shelf, &name, &entry);
                let proven = entry.from.is_empty() || entry.proven;
                if !proven && shelf.holds(&name, &entry.taken) {
                    self.prove(&name, &entry);
                }
                (name, newer)
            })
            .collect();
        let mut updates = self.updates.locked();
        if updates.past(&source, shelf.fetched()) {
            return;
        }
        updates.shelves.insert(source, shelf.fetched());
        for (name, newer) in seen {
            match newer {
                Some(newer) => drop(updates.found.insert(name, Some(newer))),
                None => drop(updates.found.remove(&name)),
            }
        }
    }

    /// 复制来的 `then` 那一份，来源里确实有。
    fn prove(&self, name: &str, then: &Entry) {
        self.file.locked().apply(|file| {
            if let Some(entry) = file.plugins.get_mut(name).filter(|now| now.same(then)) {
                entry.proven = true;
            }
        });
    }

    /// 开发模式：记下 `source` 这个目录，直接运行里面的代码，不用确认。回它的名字。
    pub fn add_dev(&self, source: &str, taken: Taken) -> Result<String, String> {
        let dir = std::fs::canonicalize(source.trim())
            .ok()
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| tf!("找不到目录 {path}", path = source.trim()))?;
        let dir = fr_core::dir::show(&dir);
        let name = runnable(Path::new(&dir))?.name;
        if taken(&name) {
            return Err(tf!(
                "插件「{name}」与随 Kuai 提供的插件同名，无法安装",
                name = name.as_str()
            ));
        }
        let plugins = self.plugins_dir()?;
        let mut file = self.file.locked();
        if plugins.join(&name).exists() || file.get().plugins.contains_key(&name) {
            return Err(tf!("插件「{name}」已安装，请先卸载", name = name.as_str()));
        }
        let entry = Entry {
            source: crate::dirs::shown(&dir),
            added: fr_core::store::now_ms(),
            enabled: true,
            dev: dir,
            ..Entry::default()
        };
        file.change(|file| {
            file.plugins.insert(name.clone(), entry);
        })
        .map_err(text)?;
        Ok(name)
    }

    /// 照装的时候的来源再取一份，放在一边，由 [`Self::swap`] 换上。
    pub fn fetch_again(&self, name: &str, login: &str, shelved: Shelved) -> Result<Staged, String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        if found.dev {
            return Err(tr("开发模式的插件直接运行目录中的代码，无需更新").to_string());
        }
        if found.source.is_empty() {
            return Err(tr("未记录此插件的来源，请卸载后重新安装").to_string());
        }
        let plugins = self.plugins_dir()?;
        let staged = match found.store {
            true => {
                let shelf = shelved(&found.source).unwrap_or_else(|| Err(absent(&found.source)))?;
                shelf.take(shelf.find(name).ok_or_else(|| lost(name))?, &plugins)?
            }
            false => source::fetch(&found.source, login, &plugins)?,
        };
        let manifest = runnable(staged.dir())?;
        match manifest.name == name {
            true => Ok(staged),
            false => Err(renamed(&manifest.name)),
        }
    }

    /// 换成取来的那一份。原来确认过的接着用；新版多要权限的、换了来源的要重新确认。运行着的先停下（Windows 上它
    /// 占着的目录改不了名），换完之前不能再起。`code`：换了来源的，记成从哪来。
    pub fn swap(&self, name: &str, staged: Staged, code: Option<&Code>) -> Result<(), String> {
        let found = (self.one(name).filter(|found| !found.dev)).ok_or_else(|| gone(name))?;
        let agreed = code.is_none() && matches!(found.state, State::Enabled | State::Disabled);
        // 照装上的那一份比，不照它的版本号
        let version = (read_manifest(staged.dir()).ok())
            .filter(|new| {
                let old = found.manifest.as_ref();
                agreed && old.is_ok_and(|old| new.grant.within(&old.grant))
            })
            .map(|new| new.version);
        let plugins = self.plugins_dir()?;
        let old = plugins.join(format!(".{name}.old"));
        tree::remove(&old);
        tree::rename(&found.dir, &old).map_err(busy)?;
        let (commit, library) = (staged.commit.clone(), staged.library.clone());
        if let Err(err) = staged.settle(&found.dir) {
            let _ = tree::rename(&old, &found.dir);
            return Err(err);
        }
        self.digests.locked().remove(name);
        self.file.locked().apply(|file| {
            // 记录丢了的，知道从哪来就补上
            if code.is_some() && !file.plugins.contains_key(name) {
                let added = fr_core::store::now_ms();
                let entry = Entry {
                    added,
                    ..Entry::default()
                };
                file.plugins.insert(name.to_string(), entry);
            }
            if let Some(entry) = file.plugins.get_mut(name) {
                entry.commit = commit;
                entry.proven = !entry.from.is_empty();
                if let Some(library) = library {
                    entry.path = library.path;
                    entry.taken = library.tree;
                }
                if let Some(code) = code {
                    entry.source = code.source.clone();
                    entry.path = code.path.clone();
                    entry.taken = code.tree.clone();
                    entry.from.clear();
                }
                entry.stamp.clear();
                entry.digest.clear();
            }
        });
        // 改了名再删：下次更新又要用这个名字
        let gone = aside(&plugins, name);
        discard(vec![match tree::rename(&old, &gone) {
            Ok(()) => gone,
            Err(_) => old,
        }]);
        self.updates.locked().found.remove(name);
        if let Some(version) = version {
            let digest = self.digest(name, &found.dir)?;
            self.file.locked().apply(|file| {
                if let Some(entry) = file.plugins.get_mut(name) {
                    entry.confirmed = digest;
                    entry.agree(entry.code(&version));
                }
            });
        }
        Ok(())
    }

    /// 装着的、有新版的变没变：开着的页面据此重读。
    pub fn mark(&self) -> String {
        let found = self.updates.locked().found.clone();
        let mut file = self.file.locked();
        let plugins = file.get().plugins.iter();
        let plugins: Vec<_> = plugins
            .map(|(name, one)| (name, &one.commit, &one.taken, &one.confirmed, one.enabled))
            .collect();
        fr_core::mcp::digest_of(&format!("{found:?}{plugins:?}"))
    }

    /// 来源里有新版的几个：名字、新的版本、是不是 `official` 那个来源的。
    pub fn outdated(&self, official: &str) -> Vec<(String, String, bool)> {
        let found = self.updates.locked().found.clone();
        let mut file = self.file.locked();
        let plugins = &file.get().plugins;
        (found.into_iter())
            .filter_map(|(name, newer)| {
                let entry = plugins.get(&name)?;
                let official = library::key(&entry.source) == library::key(official);
                Some((name, newer?, official))
            })
            .collect()
    }

    /// 卸掉：目录删掉（开发模式的只是不再记着，目录不动），记下的、指定它的选择一起去掉。它自己的
    /// 数据目录 `data` 为真才删。`rest` 是别处存着的一起删的（密码、设置），它不成就不卸，插件照原样留着。
    pub fn remove(
        &self,
        name: &str,
        data: bool,
        rest: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        let plugins = self.plugins_dir()?;
        // 先整个挪开：有文件被占着的挪不动，这时什么都还没删
        let moved = match found.dev {
            true => None,
            false => {
                let gone = aside(&plugins, name);
                tree::rename(&found.dir, &gone).map_err(busy)?;
                Some(gone)
            }
        };
        // 先不记着它，再删别处存着的：反过来，这里没写成时密码已经没了
        let before = self.file.locked().get().clone();
        let forgot = self.file.locked().change(|file| {
            file.plugins.remove(name);
            file.spans.remove(name);
            unpick(file, name);
        });
        let done = forgot.map_err(text).and_then(|()| {
            rest().inspect_err(|_| {
                let _ = self.file.locked().change(|file| *file = before);
            })
        });
        if let Err(err) = done {
            if let Some(moved) = moved {
                let _ = tree::rename(&moved, &found.dir);
            }
            return Err(err);
        }
        if let Some(dir) = self.data_dir(name) {
            match data {
                true => tree::remove(&dir),
                // 空的不留
                false => drop(std::fs::remove_dir(&dir)),
            }
        }
        self.digests.locked().remove(name);
        self.updates.locked().found.remove(name);
        discard(moved.into_iter().collect());
        Ok(())
    }

    /// 确认并启用。`digest`：确认的是哪一份，和目录现在的对不上的不启用。
    pub fn enable(&self, name: &str, digest: &str) -> Result<(), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        if found.state == State::Broken {
            return Err(found.note);
        }
        if !found.dev && digest != found.digest {
            return Err(tr("插件的文件在确认期间已更改，请重新查看后确认").to_string());
        }
        let version = found.manifest.map_or(String::new(), |one| one.version);
        let mut file = self.file.locked();
        file.change(|file| {
            let entry = file.plugins.entry(name.to_string()).or_default();
            entry.confirmed = found.digest;
            entry.enabled = true;
            if !found.dev {
                entry.agree(entry.code(&version));
            }
        })
        .map_err(text)?;
        drop(file);
        self.set_span(name, self.span(name).with(self.me()), false)
    }

    /// 随 Kuai 提供的插件里在这台上停用了的。
    pub fn off(&self) -> BTreeSet<String> {
        self.file.locked().get().off.clone()
    }

    /// 这台的机器标识是 `machine`。
    pub fn meet(&self, machine: &str) {
        let _ = self.me.set(machine.to_string());
    }

    pub fn me(&self) -> &str {
        self.me.get().map(String::as_str).unwrap_or_default()
    }

    /// 移除了几台（机器标识 → 接替它的那台，没有的是空的）：用在哪几台里跟着换。返回换了的，和换成什么：这台接替的要
    /// 照着启停（[`Self::set_span`]）。
    pub fn hand_on(&self, removed: &BTreeMap<String, String>) -> Vec<(String, Span)> {
        let mut file = self.file.locked();
        let spans = file.get().spans.iter();
        spans
            .filter_map(|(name, span)| {
                let mut now = span.clone();
                for (machine, heir) in removed {
                    now.hand_on(machine, heir);
                }
                (now != *span).then(|| (name.clone(), now))
            })
            .collect()
    }

    /// `name` 用在哪几台上。
    pub fn span(&self, name: &str) -> Span {
        let spans = self.file.locked().get().spans.get(name).cloned();
        spans.unwrap_or_default()
    }

    /// 升级成各台共用以前没写用在哪几台的：写上 `me` 这台原来启用没启用；`shipped` 是随 Kuai 提供的几个。
    pub fn spread_before(&self, me: &str, shipped: &[String]) {
        self.file.locked().apply(|file| {
            let own = (file.plugins.iter())
                .filter(|(_, entry)| !entry.confirmed.is_empty())
                .map(|(name, entry)| (name.clone(), entry.enabled));
            let shipped = (shipped.iter()).map(|name| (name.clone(), !file.off.contains(name)));
            for (name, on) in own.chain(shipped).collect::<Vec<_>>() {
                (file.spans.entry(name)).or_insert_with(|| Span::before(me, on));
            }
        });
    }

    /// `name` 改成用在 `span` 这几台上（`shipped`：随 Kuai 提供的）。这台不在里面就停用：不运行，选的时候当它不在，指定
    /// 它的选择去掉。
    pub fn set_span(&self, name: &str, span: Span, shipped: bool) -> Result<(), String> {
        let on = span.on(self.me());
        let mut file = self.file.locked();
        file.change(|file| {
            match (shipped, file.plugins.get_mut(name)) {
                (true, _) if on => drop(file.off.remove(name)),
                (true, _) => drop(file.off.insert(name.to_string())),
                // 开发模式的不用确认
                (_, Some(entry)) => {
                    entry.enabled = on && !(entry.confirmed.is_empty() && entry.dev.is_empty())
                }
                (_, None) => {}
            }
            if !on {
                unpick(file, name);
            }
            match span.is_default() {
                true => drop(file.spans.remove(name)),
                false => drop(file.spans.insert(name.to_string(), span)),
            }
        })
        .map_err(text)
    }

    /// 从插件源装过的 `name`：插件源的地址，它的保密项归谁。目录已经没了的也算。
    pub fn shelved(&self, name: &str) -> Option<(String, Owner)> {
        let entry = self.entry(name)?;
        let shelved = entry.dev.is_empty() && !entry.path.is_empty();
        shelved.then(|| (entry.source.clone(), entry.owner(name)))
    }

    /// 装过的 `name` 现在随 Kuai 提供：装的这份代码不要了，数据、指定它的选择接着用；停用着的还是停用。
    pub fn hand_over(&self, name: &str) -> Result<(), String> {
        let plugins = self.plugins_dir()?;
        let (dir, moved) = (plugins.join(name), aside(&plugins, name));
        // 上次换到一半退出的，目录已经挪走了
        let there = dir.is_dir();
        if there {
            tree::rename(&dir, &moved).map_err(busy)?;
        }
        let done = self.file.locked().change(|file| {
            let entry = file.plugins.remove(name);
            // 启用过又停用的；装了还没启用的不算
            if entry.is_some_and(|entry| !entry.enabled && !entry.confirmed.is_empty()) {
                file.off.insert(name.to_string());
            }
        });
        if let Err(err) = done {
            if there {
                let _ = tree::rename(&moved, &dir);
            }
            return Err(text(err));
        }
        self.digests.locked().remove(name);
        self.updates.locked().found.remove(name);
        discard(vec![moved]);
        Ok(())
    }

    /// 各家程序选了谁。
    pub fn picks(&self) -> BTreeMap<String, Picked> {
        self.file.locked().get().picks.clone()
    }

    /// 指定 `program` 整家（`group` 是空的）或其中一个组由 `plugin` 做；`plugin` 是空的改回自动。
    pub fn pick(&self, program: &str, group: &str, plugin: &str) -> Result<(), String> {
        let mut file = self.file.locked();
        file.change(|file| {
            let picked = file.picks.entry(program.to_string()).or_default();
            match (group.is_empty(), plugin.is_empty()) {
                (true, _) => picked.all = plugin.to_string(),
                (false, true) => drop(picked.groups.remove(group)),
                (false, false) => drop(picked.groups.insert(group.into(), plugin.into())),
            }
            if picked.empty() {
                file.picks.remove(program);
            }
        })
        .map_err(text)
    }

    /// 某种后缀的文件指定由谁打开：后缀 → `插件/编号`。
    pub fn openers(&self) -> BTreeMap<String, String> {
        self.file.locked().get().openers.clone()
    }

    /// 指定后缀 `extension` 的由 `offer` 打开；空的改回自动。
    pub fn set_opener(&self, extension: &str, offer: &str) -> Result<(), String> {
        let mut file = self.file.locked();
        file.change(|file| match offer.is_empty() {
            true => drop(file.openers.remove(extension)),
            false => drop(file.openers.insert(extension.into(), offer.into())),
        })
        .map_err(text)
    }
}

/// 上次装、更新、卸载做到一半退出了的：换到一半的换回去，取到一半的、换下来的删掉。
fn tidy(plugins: &Path) {
    let mut left = Vec::new();
    for entry in std::fs::read_dir(plugins).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with(STAGED) || name.starts_with(GONE) {
            left.push(entry.path());
        } else if let Some(one) =
            (name.strip_prefix('.')).and_then(|name| name.strip_suffix(".old"))
        {
            let target = plugins.join(one);
            match target.exists() {
                true => left.push(entry.path()),
                // 换不回去的留着，下次再试：只有这一份了
                false => drop(std::fs::rename(entry.path(), &target)),
            }
        }
    }
    discard(left);
}

/// 另起一个线程删：里面可能有几万个文件。
fn discard(dirs: Vec<PathBuf>) {
    if !dirs.is_empty() {
        std::thread::spawn(move || dirs.iter().for_each(|dir| tree::remove(dir)));
    }
}

/// 换下来的、卸掉的先改成什么名字。
fn aside(plugins: &Path, name: &str) -> PathBuf {
    plugins.join(format!("{GONE}{name}-{}", fr_core::store::now_ms()))
}

fn busy(err: std::io::Error) -> String {
    tf!("无法移动插件的目录，其中的文件可能正被使用：{err}", err)
}

fn gone(name: &str) -> String {
    tf!("未安装插件「{name}」", name = name)
}

fn renamed(to: &str) -> String {
    tf!("来源中的插件已改名为「{manifest}」", manifest = to)
}

/// 开发模式的一个：不算摘要、不用确认，清单读得了、没停用就能用。
fn look_dev(name: &str, entry: Entry) -> Found {
    let dir = PathBuf::from(&entry.dev);
    let manifest = read_manifest(&dir).and_then(|manifest| match manifest.name == name {
        true => Ok(manifest),
        false => Err(tf!(
            "清单中的名称已改为「{manifest}」，请卸载后重新关联",
            manifest = manifest.name.as_str()
        )),
    });
    let (state, note) = match &manifest {
        Err(err) => (State::Broken, err.clone()),
        Ok(manifest) if !manifest.runnable() => {
            (State::Broken, tr("清单未写明如何运行（run）").to_string())
        }
        Ok(_) if !entry.enabled => (State::Disabled, String::new()),
        Ok(_) => (State::Enabled, String::new()),
    };
    Found {
        name: name.to_string(),
        dir,
        manifest,
        state,
        note,
        owner: entry.owner(name),
        source: entry.source,
        store: false,
        from: String::new(),
        proven: true,
        digest: String::new(),
        added: entry.added,
        dev: true,
        newer: None,
        unchecked: false,
    }
}

/// 指定 `name` 的选择都去掉（卸了、停用了）。
fn unpick(file: &mut File, name: &str) {
    for picked in file.picks.values_mut() {
        if picked.all == name {
            picked.all.clear();
        }
        picked.groups.retain(|_, plugin| plugin != name);
    }
    file.picks.retain(|_, picked| !picked.empty());
    let dotted = format!("{name}/");
    file.openers.retain(|_, offer| !offer.starts_with(&dotted));
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let text = tree::read(dir, MANIFEST, MANIFEST_MAX).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound if !several(dir).is_empty() => {
            tr("此仓库包含多个插件：请先添加为来源，再从插件库中安装").to_string()
        }
        std::io::ErrorKind::NotFound => tf!("目录中没有 {file}", file = MANIFEST),
        _ => tf!("无法读取 {file}：{err}", file = MANIFEST, err = err),
    })?;
    Manifest::parse(&text)
}

/// 目录是一个插件源（[`library`]）的：里面各个插件的目录。
pub fn several(dir: &Path) -> Vec<PathBuf> {
    let found = std::fs::read_dir(dir.join(library::PLUGINS));
    let mut found: Vec<PathBuf> = (found.into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|dir| dir.join(MANIFEST).is_file())
        .collect();
    found.sort();
    found
}

/// 目录里的清单，写明了怎么运行的才行。
pub fn runnable(dir: &Path) -> Result<Manifest, String> {
    let manifest = read_manifest(dir)?;
    match manifest.runnable() {
        true => Ok(manifest),
        false => Err(tr("清单未写明如何运行（run）").to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"
protocol = 4
name = "pi-fix"
version = "0.1.0"
run = ["node", "main.js"]

[agent]
for = "claude"

[[agent.group]]
id = "screen"
features = [{ id = "view" }]
"#;

    /// 没有插件源
    fn none(_: &str) -> Option<Result<Arc<Shelf>, String>> {
        None
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuaid-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn source(dir: &Path) -> PathBuf {
        let source = dir.join("src");
        std::fs::create_dir_all(source.join("lib")).unwrap();
        std::fs::write(source.join(MANIFEST), TEXT).unwrap();
        std::fs::write(source.join("main.js"), "// 1").unwrap();
        std::fs::write(source.join("lib/a.js"), "// a").unwrap();
        std::fs::create_dir_all(source.join(".git")).unwrap();
        std::fs::write(source.join(".git/HEAD"), "x").unwrap();
        source
    }

    fn add(store: &Installed, from: &Path) -> Result<String, String> {
        store.add(&from.to_string_lossy(), "", &|name| name == "builtin")
    }

    fn update(store: &Installed) -> Result<(), String> {
        store.swap("pi-fix", store.fetch_again("pi-fix", "", &none)?, None)
    }

    fn reopened(dir: &Path) -> Installed {
        let store = Installed::default();
        store.load(dir.join("home"));
        store
    }

    /// 等另一个线程删完：放插件的目录里只剩 `left`。
    fn settled(plugins: &Path, left: &[&str]) {
        let since = std::time::Instant::now();
        loop {
            let mut names: Vec<String> = (std::fs::read_dir(plugins).unwrap().flatten())
                .map(|entry| entry.file_name().into_string().unwrap())
                .collect();
            names.sort();
            if names == left {
                return;
            }
            assert!(since.elapsed().as_secs() < 10, "{names:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn 写错来源的不拷_和随附的同名的不装() {
        let dir = scratch("wrong");
        let store = reopened(&dir);
        let from = source(&dir);
        // 不是插件的目录
        assert!(add(&store, &dir).unwrap_err().contains(MANIFEST));
        // 包着插件的目录的：会读到自己正在写的
        std::fs::write(dir.join(MANIFEST), TEXT).unwrap();
        assert!(add(&store, &dir).is_err());
        settled(&dir.join("home/plugins"), &[]);
        std::fs::write(from.join(MANIFEST), TEXT.replace("pi-fix", "builtin")).unwrap();
        assert!(add(&store, &from).is_err());
        settled(&dir.join("home/plugins"), &[]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 做到一半退出的_下次收拾好() {
        let dir = scratch("tidy");
        let from = source(&dir);
        add(&reopened(&dir), &from).unwrap();
        let plugins = dir.join("home/plugins");
        // 更新换到一半：新的还没放上
        std::fs::rename(plugins.join("pi-fix"), plugins.join(".pi-fix.old")).unwrap();
        for left in [".staged-1", ".gone-pi-fix-2"] {
            std::fs::create_dir_all(plugins.join(left).join("sub")).unwrap();
        }
        assert!(reopened(&dir).one("pi-fix").is_some());
        settled(&plugins, &["pi-fix"]);
        // 换好了、旧的没删完
        std::fs::create_dir_all(plugins.join(".pi-fix.old")).unwrap();
        assert!(reopened(&dir).one("pi-fix").is_some());
        settled(&plugins, &["pi-fix"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 更新来的大小和改动时刻一样_摘要也跟着换() {
        let dir = scratch("same");
        let store = reopened(&dir);
        let from = source(&dir);
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let write = |text: &str| {
            std::fs::write(from.join("main.js"), text).unwrap();
            let file = std::fs::File::options()
                .write(true)
                .open(from.join("main.js"));
            file.unwrap().set_modified(at).unwrap();
        };
        write("run(1)");
        add(&store, &from).unwrap();
        let digest = store.one("pi-fix").unwrap().digest;
        store.enable("pi-fix", &digest).unwrap();
        write("run(2)");
        assert!(store.check_updates(&|_| String::new(), &none));
        assert!(store.one("pi-fix").unwrap().newer.is_some());
        update(&store).unwrap();
        for store in [store, reopened(&dir)] {
            let found = store.one("pi-fix").unwrap();
            assert_eq!(found.state, State::Enabled);
            assert_ne!(found.digest, digest);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 卸载时别处的没删成_插件照原样留着() {
        let dir = scratch("stay");
        let store = reopened(&dir);
        add(&store, &source(&dir)).unwrap();
        let digest = store.one("pi-fix").unwrap().digest;
        store.enable("pi-fix", &digest).unwrap();
        let failed = store.remove("pi-fix", true, || Err("删不掉".into()));
        assert_eq!(failed.unwrap_err(), "删不掉");
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        assert_eq!(reopened(&dir).one("pi-fix").unwrap().state, State::Enabled);
        // 先不记着它，再删别处的（密码）：没写成时密码还在
        let kept = || std::fs::read_to_string(dir.join("home/plugins.json")).unwrap();
        let forgot = || Ok(assert!(!kept().contains("pi-fix")));
        store.remove("pi-fix", true, forgot).unwrap();
        settled(&dir.join("home/plugins"), &[]);
        assert!(reopened(&dir).all().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 摘要存着_重启以后目录没变的不重算() {
        let dir = scratch("kept");
        let store = reopened(&dir);
        add(&store, &source(&dir)).unwrap();
        let digest = store.one("pi-fix").unwrap().digest;
        // 换成假的：没重算的才读得到它
        let path = dir.join("home/plugins.json");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&digest));
        std::fs::write(&path, text.replace(&digest, "0123")).unwrap();
        let store = reopened(&dir);
        assert_eq!(store.one("pi-fix").unwrap().digest, "0123");
        let extra = store.one("pi-fix").unwrap().dir.join("b.js");
        std::fs::write(&extra, "").unwrap();
        assert_ne!(store.one("pi-fix").unwrap().digest, "0123");
        std::fs::remove_file(&extra).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().digest, digest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2.24 的摘要算法不一样，也没记确认的是哪一份。
    #[test]
    fn 以前确认过的不用再确认_是哪一份补上() {
        let dir = scratch("before");
        let at = dir.join("home/plugins/pi-fix");
        std::fs::create_dir_all(at.join("lib")).unwrap();
        for (name, text) in [(MANIFEST, TEXT), ("main.js", "// 1"), ("lib/a.js", "// a")] {
            std::fs::write(at.join(name), text).unwrap();
        }
        let open = |enabled: bool| {
            let old = serde_json::json!({ "plugins": { "pi-fix": {
                "source": "https://example.com/pi-fix.git", "commit": "c1", "added": 5,
                // 照那时的算法另算的
                "confirmed": "96a1a5780d6c8bd67f4e7b5a91e3396e7f4e1e5ebd741e6ec18506a9788e411f",
                "stamp": "x", "enabled": enabled,
            }}});
            std::fs::write(dir.join("home/plugins.json"), old.to_string()).unwrap();
            reopened(&dir)
        };
        let agreed = |store: &Installed| {
            let mut noted = store.noted().unwrap();
            assert_eq!(noted.len(), 1);
            noted.remove(0).agreed
        };
        for (enabled, state) in [(true, State::Enabled), (false, State::Disabled)] {
            let store = open(enabled);
            assert_eq!(store.one("pi-fix").unwrap().state, state);
            let one = agreed(&store).unwrap();
            assert_eq!(
                (one.code.commit.as_str(), one.code.version.as_str()),
                ("c1", "0.1.0")
            );
            assert!(one.at.abs_diff(fr_core::store::now_ms()) < 60_000);
            // 重启以后照记下的，不用再认
            let store = reopened(&dir);
            assert_eq!(store.one("pi-fix").unwrap().state, state);
            assert_eq!(agreed(&store).unwrap(), one);
        }
        // 确认以后变过的照旧要确认，不算在用
        std::fs::write(at.join("main.js"), "// 2").unwrap();
        let store = open(true);
        assert_eq!(store.one("pi-fix").unwrap().state, State::Changed);
        assert_eq!(agreed(&store), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 记在地址里的登录拆出来() {
        let dir = scratch("login");
        std::fs::create_dir_all(dir.join("home/plugins")).unwrap();
        let path = dir.join("home/plugins.json");
        let old = r#"{ "plugins": {
            "a": { "source": "https://me:token@example.com/a.git" },
            "b": { "source": "https://example.com/b.git" }
        } }"#;
        std::fs::write(&path, old).unwrap();
        let store = reopened(&dir);
        let taken = store.take_logins();
        assert_eq!(
            taken,
            [(
                Owner::new("a", "https://example.com/a.git"),
                "me:token".to_string()
            )]
        );
        assert_eq!(taken[0].0, store.owner("a"));
        assert!(!std::fs::read_to_string(&path).unwrap().contains("token"));
        assert!(store.take_logins().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 装上未确认_确认后启用_文件变了要重新确认() {
        let dir = scratch("confirm");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        let name = add(&store, &from).unwrap();
        assert_eq!(name, "pi-fix");
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Unconfirmed);
        assert!(!found.dir.join(".git").exists());
        assert!(found.dir.join("lib/a.js").exists());
        assert!(store.usable("pi-fix").is_err());
        // 再装一次：已经有了
        assert!(add(&store, &from).is_err());
        // 确认的不是现在这一份：不启用
        assert!(store.enable("pi-fix", "0000").is_err());
        store.enable("pi-fix", &found.digest).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        assert!(store.usable("pi-fix").is_ok());

        // 重新读一遍还在
        let again = Installed::default();
        again.load(dir.join("home"));
        assert_eq!(again.one("pi-fix").unwrap().state, State::Enabled);

        // 改了一个文件（大小也变了）：要重新确认
        std::fs::write(found.dir.join("lib/a.js"), "// changed").unwrap();
        let changed = store.one("pi-fix").unwrap();
        assert_eq!(changed.state, State::Changed);
        assert!(store.usable("pi-fix").is_err());
        store.enable("pi-fix", &changed.digest).unwrap();
        assert!(store.usable("pi-fix").is_ok());

        // 停用：指定它的选择去掉
        store.pick("claude", "", "pi-fix").unwrap();
        store.pick("claude", "screen", "pi-fix").unwrap();
        store.pick("codex", "screen", "other").unwrap();
        store.set_span("pi-fix", Span::none(), false).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Disabled);
        let picks = store.picks();
        assert!(!picks.contains_key("claude"));
        assert_eq!(picks["codex"].groups["screen"], "other");

        store.remove("pi-fix", false, || Ok(())).unwrap();
        assert!(store.one("pi-fix").is_none());
        assert!(store.all().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 开发模式_直接用那个目录_不用确认_卸载不删目录() {
        let dir = scratch("dev");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        assert_eq!(
            store.add_dev(&from.to_string_lossy(), &|_| false).unwrap(),
            "pi-fix"
        );
        let found = store.one("pi-fix").unwrap();
        assert!(found.dev);
        assert_eq!(found.state, State::Enabled);
        assert_eq!(
            std::fs::canonicalize(&found.dir).unwrap(),
            std::fs::canonicalize(&from).unwrap()
        );
        assert!(store.usable("pi-fix").is_ok());
        assert_eq!(store.all().len(), 1);
        // 同名的不能再装、再关联
        assert!(add(&store, &from).is_err());
        assert!(store.add_dev(&from.to_string_lossy(), &|_| false).is_err());
        assert!(update(&store).is_err());
        // 改了文件：还是能用，目录的样子变了（据此重起）；依赖、样本、版本库里的不算
        let before = store.dev_stamp("pi-fix").unwrap();
        std::fs::create_dir_all(from.join("node_modules/x")).unwrap();
        std::fs::write(from.join("node_modules/x/index.js"), "// dep").unwrap();
        std::fs::write(from.join(".git/HEAD"), "changed").unwrap();
        assert_eq!(store.dev_stamp("pi-fix").unwrap(), before);
        std::fs::write(from.join("main.js"), "// changed").unwrap();
        assert_ne!(store.dev_stamp("pi-fix").unwrap(), before);
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        // 停用、再启用不用摘要
        store.set_span("pi-fix", Span::none(), false).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Disabled);
        store.enable("pi-fix", "").unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        // 清单坏了：不能用，写明原因
        std::fs::write(from.join(MANIFEST), "name = ").unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Broken);
        // 卸载：只是不再记着，目录还在；数据目录要了才删
        let data = store.data_dir("pi-fix").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("kept.txt"), "12345").unwrap();
        assert_eq!(store.data_size("pi-fix"), Some(5));
        store.remove("pi-fix", true, || Ok(())).unwrap();
        assert!(store.one("pi-fix").is_none());
        assert!(from.join("main.js").exists());
        assert!(!data.exists());
        assert_eq!(store.data_size("pi-fix"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 更新照原来的来源再取_接着用_多要权限的才重新确认() {
        let dir = scratch("update");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        add(&store, &from).unwrap();
        let found = store.one("pi-fix").unwrap();
        store.enable("pi-fix", &found.digest).unwrap();
        // 来源没变：更新完还是启用着
        update(&store).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        std::fs::write(from.join("main.js"), "// 2 changed").unwrap();
        update(&store).unwrap();
        let updated = store.one("pi-fix").unwrap();
        assert_eq!(updated.state, State::Enabled);
        assert_eq!(
            std::fs::read_to_string(updated.dir.join("main.js")).unwrap(),
            "// 2 changed"
        );
        // 停用着的更新完还是停用
        store.set_span("pi-fix", Span::none(), false).unwrap();
        std::fs::write(from.join("main.js"), "// 3 changed").unwrap();
        update(&store).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Disabled);
        let digest = store.one("pi-fix").unwrap().digest;
        store.enable("pi-fix", &digest).unwrap();
        // 自己改了文件、还没确认的：更新也不替人确认
        std::fs::write(updated.dir.join("main.js"), "// mine").unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Changed);
        update(&store).unwrap();
        assert_eq!(
            store.one("pi-fix").unwrap().state,
            State::Enabled,
            "换回了确认过的"
        );
        std::fs::write(updated.dir.join("main.js"), "// mine").unwrap();
        std::fs::write(from.join("main.js"), "// 4 changed").unwrap();
        update(&store).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Changed);
        let digest = store.one("pi-fix").unwrap().digest;
        store.enable("pi-fix", &digest).unwrap();
        // 新版多要了权限
        let manifest = std::fs::read_to_string(from.join(MANIFEST)).unwrap();
        let more = manifest + "\n[grant]\nmemory = \"read\"\n";
        std::fs::write(from.join(MANIFEST), more).unwrap();
        update(&store).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 来源变了看得出有新版_更新后不再提示() {
        let dir = scratch("newer");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        add(&store, &from).unwrap();
        // 来源没变：没有新版（来源里的 `.git` 不算）
        assert!(!store.check_updates(&|_| String::new(), &none));
        assert_eq!(store.one("pi-fix").unwrap().newer, None);
        std::fs::write(from.join("main.js"), "// 2 changed").unwrap();
        assert!(store.check_updates(&|_| String::new(), &none));
        assert_eq!(store.one("pi-fix").unwrap().newer, Some(String::new()));
        // 再看一次结果一样
        assert!(!store.check_updates(&|_| String::new(), &none));
        update(&store).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().newer, None);
        assert!(!store.check_updates(&|_| String::new(), &none));
        // 来源没了：写明没看成，不当成没有新版
        std::fs::rename(&from, dir.join("away")).unwrap();
        assert!(store.check_updates(&|_| String::new(), &none));
        let found = store.one("pi-fix").unwrap();
        assert!(found.unchecked && found.newer.is_none());
        std::fs::rename(dir.join("away"), &from).unwrap();
        assert!(store.check_updates(&|_| String::new(), &none));
        assert!(!store.one("pi-fix").unwrap().unchecked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 打成一份装到另一处_内容一样_未确认_路径往外的不装() {
        let dir = scratch("pack");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        add(&store, &from).unwrap();
        let (pack, bytes) = store.export("pi-fix").unwrap();
        let paths: Vec<&str> = pack.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["lib/a.js", "main.js", MANIFEST]);
        // 目录装的：来源不带过去
        assert_eq!((pack.source.as_str(), pack.commit.as_str()), ("", ""));
        let pack = Pack {
            from: "dev".into(),
            source: "https://me:token@example.com/a.git".into(),
            ..pack
        };

        let other = Installed::default();
        other.load(dir.join("other"));
        assert_eq!(
            other
                .import(&pack, &bytes, &|_| false, &|_, _, _| false)
                .unwrap(),
            "pi-fix"
        );
        let there = other.one("pi-fix").unwrap();
        assert_eq!(there.state, State::Unconfirmed);
        assert_eq!(there.digest, store.one("pi-fix").unwrap().digest);
        // 来源是对方说的：写明从哪台来的，存的保密项不和自己从那里装的混在一起
        assert_eq!(there.source, "https://example.com/a.git");
        assert_eq!(there.from, "dev");
        assert_ne!(there.owner, Owner::new("pi-fix", &there.source));
        // 已经有了的不盖
        assert!(
            other
                .import(&pack, &bytes, &|_| false, &|_, _, _| false)
                .is_err()
        );

        // 内容不全、路径往外的不装，也不留下东西
        let third = Installed::default();
        third.load(dir.join("third"));
        assert!(
            third
                .import(&pack, &bytes[1..], &|_| false, &|_, _, _| false)
                .is_err()
        );
        let mut bad = pack.clone();
        bad.files[0].path = "../out.js".into();
        assert!(
            third
                .import(&bad, &bytes, &|_| false, &|_, _, _| false)
                .is_err()
        );
        assert!(!dir.join("third/plugins/out.js").exists());
        assert!(third.all().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 清单不对的装不上_名字和目录不一致的不能用() {
        let dir = scratch("broken");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        std::fs::write(
            from.join(MANIFEST),
            TEXT.replace("run = [\"node\", \"main.js\"]", ""),
        )
        .unwrap();
        assert!(add(&store, &from).is_err());
        std::fs::remove_file(from.join(MANIFEST)).unwrap();
        assert!(add(&store, &from).is_err());
        assert!(add(&store, &dir.join("nowhere")).is_err());
        // 装到一半留下的不算
        assert!(store.all().is_empty());
        // 手放进去的、名字对不上的
        let odd = dir.join("home/plugins/odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(MANIFEST), TEXT).unwrap();
        let found = store.one("odd").unwrap();
        assert_eq!(found.state, State::Broken);
        assert!(store.enable("odd", &found.digest).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn 有链接指到目录外面的不给确认() {
        let dir = scratch("link");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        std::os::unix::fs::symlink("lib/a.js", from.join("inside")).unwrap();
        add(&store, &from).unwrap();
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Unconfirmed);
        std::os::unix::fs::symlink("/etc/hostname", found.dir.join("outside")).unwrap();
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Broken);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
