//! 另装的插件（`~/.kuai/plugins/<名字>/`）：装、更新、卸，确认过没有，各家程序选了谁。
//!
//! 记在 `~/.kuai/plugins.json`。装上是「未确认」，不运行；启用时确认的是目录现在的内容（整个目录的
//! 摘要），之后任何文件变了都要重新确认。目录里有指到外面的链接的不给确认。每次起它之前先看一眼
//! 目录的大小和改动时刻（[`stamp`]），变了才重算摘要。
//!
//! 开发模式（写插件的人用）：不拷进来，记下的是一个目录，直接运行里面的代码，不用确认；文件变了
//! 下次用到时重起（[`Installed::dev_stamp`]）。
//!
//! 设计见 `docs/design/native-chat/插件框架.md` 2.2、2.7。

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fr_core::i18n::tr;
use fr_core::plugins::State;
use fr_core::tf;
use fr_plugin::manifest::Manifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::sync::LockExt as _;

/// 清单文件
pub const MANIFEST: &str = "plugin.toml";
/// git 取下来的最多等多久
const CLONE_SECS: u64 = 300;
/// 问远端现在是哪个提交最多等多久
const REMOTE_SECS: u64 = 20;
/// 打成一份（装到其他主机）最多这么大
const PACK_MAX: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// 从哪装的：目录或 git 地址
    #[serde(default)]
    source: String,
    /// git 装的：取下来的是哪个提交
    #[serde(default, skip_serializing_if = "String::is_empty")]
    commit: String,
    /// 什么时候装的（1970 年以来的毫秒数）：自动选择时先装的在前
    #[serde(default)]
    added: u64,
    /// 确认时整个目录的摘要；没确认过是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    confirmed: String,
    /// 摘要对得上时目录的样子（[`stamp`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    stamp: String,
    #[serde(default)]
    enabled: bool,
    /// 开发模式：直接运行这个目录里的代码（完整路径）；不是开发模式是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    dev: String,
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    plugins: BTreeMap<String, Entry>,
    #[serde(default)]
    picks: BTreeMap<String, Picked>,
    /// 某种后缀的文件指定由谁打开：后缀 → `插件/编号`
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    openers: BTreeMap<String, String>,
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
    /// 目录现在的摘要（算不出是空的）
    pub digest: String,
    pub added: u64,
    /// 开发模式
    pub dev: bool,
    /// 来源里有新版（[`Installed::check_updates`] 看到的）：git 的是新提交的短号
    pub newer: Option<String>,
    /// 上次看有没有新版时来源访问不了
    pub unchecked: bool,
}

#[derive(Default)]
pub struct Installed {
    /// `~/.kuai`；没设的没有另装的（测试）
    root: Mutex<Option<PathBuf>>,
    file: Mutex<File>,
    /// 算过的摘要：名字 → 当时目录的样子、摘要
    digests: Mutex<BTreeMap<String, (String, String)>>,
    /// 来源里有新版的：名字 → 新提交的短号（目录装的是空的）；来源访问不了的是 None
    updates: Mutex<BTreeMap<String, Option<String>>>,
}

impl Installed {
    /// 从 `root`（`~/.kuai`）读记下的，之后的改动写回去。
    pub fn load(&self, root: PathBuf) {
        let path = root.join("plugins.json");
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(file) => *self.file.locked() = file,
                Err(err) => {
                    crate::daemon::log(&format!("{} 已损坏，改名留着：{err}", path.display()));
                    let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => crate::daemon::log(&format!("无法读取 {}：{err}", path.display())),
        }
        *self.root.locked() = Some(root);
    }

    fn root(&self) -> Result<PathBuf, String> {
        (self.root.locked().clone()).ok_or_else(|| tr("此主机无法安装插件").to_string())
    }

    /// 装插件的目录：`~/.kuai/plugins`。
    fn plugins_dir(&self) -> Result<PathBuf, String> {
        Ok(self.root()?.join("plugins"))
    }

    /// 给插件放自己数据的目录：`~/.kuai/plugin-data/<名字>`。
    pub fn data_dir(&self, name: &str) -> Option<PathBuf> {
        Some(self.root().ok()?.join("plugin-data").join(name))
    }

    /// 它存的数据占多少字节；数据目录还没有、是空的（起它的时候就建好了）是 None。
    pub fn data_size(&self, name: &str) -> Option<u64> {
        let dir = self.data_dir(name).filter(|dir| dir.is_dir())?;
        let files = walk(&dir).ok().filter(|files| !files.is_empty())?;
        Some(
            (files.iter())
                .filter_map(|(_, path, _)| std::fs::symlink_metadata(path).ok())
                .map(|meta| meta.len())
                .sum(),
        )
    }

    /// 开发模式的插件：目录现在的样子（[`watch_stamp`]）。不是开发模式的是 None。
    pub fn dev_stamp(&self, name: &str) -> Option<String> {
        let dir = self.file.locked().plugins.get(name)?.dev.clone();
        (!dir.is_empty()).then(|| watch_stamp(Path::new(&dir)))
    }

    fn save(&self, file: &File) {
        let Ok(root) = self.root() else {
            return;
        };
        let path = root.join("plugins.json");
        let written = serde_json::to_vec_pretty(file)
            .map_err(std::io::Error::other)
            .and_then(|text| {
                let temp = path.with_extension("tmp");
                std::fs::create_dir_all(&root)?;
                std::fs::write(&temp, text)?;
                std::fs::rename(&temp, &path)
            });
        if let Err(err) = written {
            crate::daemon::log(&format!("无法保存 {}：{err}", path.display()));
        }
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
            // 装到一半的
            .filter(|name| !name.starts_with('.'))
            .collect();
        // 开发模式的不在这个目录里
        for (name, entry) in &self.file.locked().plugins {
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
        let dev = (self.file.locked().plugins.get(name)).is_some_and(|entry| !entry.dev.is_empty());
        (valid_name(name) && (dev || dir.join(name).is_dir())).then(|| self.look(&dir, name))
    }

    fn look(&self, plugins: &Path, name: &str) -> Found {
        let entry = (self.file.locked().plugins.get(name).cloned()).unwrap_or_default();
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
        let (state, note) = match (&manifest, &digest) {
            (Err(err), _) | (_, Err(err)) => (State::Broken, err.clone()),
            (Ok(manifest), _) if manifest.run.is_empty() => {
                (State::Broken, tr("清单未写明如何运行（run）").to_string())
            }
            (Ok(_), Ok(_)) if entry.confirmed.is_empty() => (State::Unconfirmed, String::new()),
            (Ok(_), Ok(digest)) if *digest != entry.confirmed => (State::Changed, String::new()),
            (Ok(_), Ok(_)) if !entry.enabled => (State::Disabled, String::new()),
            (Ok(_), Ok(_)) => (State::Enabled, String::new()),
        };
        let update = self.updates.locked().get(name).cloned();
        Found {
            name: name.to_string(),
            dir,
            manifest,
            state,
            note,
            source: entry.source,
            digest: digest.unwrap_or_default(),
            added: entry.added,
            dev: false,
            unchecked: update == Some(None),
            newer: update.flatten(),
        }
    }

    /// 目录现在的摘要。目录的样子没变的用上次算的。
    fn digest(&self, name: &str, dir: &Path) -> Result<String, String> {
        let now = stamp(dir)?;
        if let Some((at, digest)) = self.digests.locked().get(name)
            && *at == now
        {
            return Ok(digest.clone());
        }
        let digest = digest(dir)?;
        (self.digests.locked()).insert(name.to_string(), (now, digest.clone()));
        Ok(digest)
    }

    /// 起它之前：还是确认过的那一份吗。目录的样子和记下的一样就算是；不一样的重算摘要。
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

    /// 装一个：`source` 是主机上的目录或 git 地址。装上是未确认的。回它的名字。
    pub fn add(&self, source: &str) -> Result<String, String> {
        let source = source.trim();
        if source.is_empty() {
            return Err(tr("未指定来源").to_string());
        }
        let plugins = self.plugins_dir()?;
        std::fs::create_dir_all(&plugins).map_err(|err| err.to_string())?;
        let (staged, commit) = fetch(source, &plugins)?;
        self.place(&plugins, staged, shown_source(source), commit)
    }

    /// 取下来放在 `staged` 的一份装上：照清单里的名字挪到位、记下来源。装不上的把 `staged` 删掉。
    fn place(
        &self,
        plugins: &Path,
        staged: PathBuf,
        source: String,
        commit: String,
    ) -> Result<String, String> {
        let placed = (|| {
            let manifest = read_manifest(&staged)?;
            if manifest.run.is_empty() {
                return Err(tr("清单未写明如何运行（run）").to_string());
            }
            let target = plugins.join(&manifest.name);
            if target.exists() {
                return Err(tf!(
                    "插件「{name}」已安装。更新请运行 kuai plugin update {name}",
                    name = manifest.name.as_str()
                ));
            }
            // 开发模式关联着同名的
            let linked = (self.file.locked().plugins.get(&manifest.name))
                .is_some_and(|entry| !entry.dev.is_empty());
            if linked {
                return Err(tf!(
                    "插件「{name}」已安装，请先卸载",
                    name = manifest.name.as_str()
                ));
            }
            std::fs::rename(&staged, &target).map_err(|err| err.to_string())?;
            Ok(manifest.name)
        })();
        let name = match placed {
            Ok(name) => name,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&staged);
                return Err(err);
            }
        };
        let mut file = self.file.locked();
        let entry = Entry {
            source,
            commit,
            added: fr_core::store::now_ms(),
            ..Entry::default()
        };
        file.plugins.insert(name.clone(), entry);
        self.save(&file);
        Ok(name)
    }

    /// 把一个插件打成一份：清单和各个文件的内容（`.git` 不带）。目录里有链接的不打。
    pub fn export(&self, name: &str) -> Result<(fr_core::plugins::Pack, Vec<u8>), String> {
        use fr_core::plugins::{Pack, PackFile};
        let found = self.one(name).ok_or_else(|| gone(name))?;
        let entry = (self.file.locked().plugins.get(name).cloned()).unwrap_or_default();
        let (mut files, mut bytes) = (Vec::new(), Vec::new());
        for (relative, path, link) in walk(&found.dir)? {
            if relative == ".git" || relative.starts_with(".git/") {
                continue;
            }
            if link {
                return Err(tf!(
                    "目录中有链接，无法复制：{path}",
                    path = relative.as_str()
                ));
            }
            let content = std::fs::read(&path).map_err(|err| err.to_string())?;
            if (bytes.len() + content.len()) as u64 > PACK_MAX {
                return Err(tr("插件超过 64 MB，无法复制").to_string());
            }
            files.push(PackFile {
                path: relative,
                len: content.len() as u64,
                exec: executable(&path),
            });
            bytes.extend_from_slice(&content);
        }
        // 目录装的：来源是那台主机上的路径，带过去没有用
        let git = is_git(&entry.source);
        let pack = Pack {
            name: name.to_string(),
            source: git.then(|| entry.source.clone()).unwrap_or_default(),
            commit: git.then(|| entry.commit.clone()).unwrap_or_default(),
            files,
        };
        Ok((pack, bytes))
    }

    /// 装一份打好的（[`Self::export`]）。装上是未确认的。回它的名字。
    pub fn import(&self, pack: &fr_core::plugins::Pack, bytes: &[u8]) -> Result<String, String> {
        let total: u64 = pack.files.iter().map(|file| file.len).sum();
        if total != bytes.len() as u64 || total > PACK_MAX {
            return Err(tr("收到的插件内容不完整").to_string());
        }
        let plugins = self.plugins_dir()?;
        std::fs::create_dir_all(&plugins).map_err(|err| err.to_string())?;
        let staged = plugins.join(format!(".staged-{}", fr_core::store::now_ms()));
        let _ = std::fs::remove_dir_all(&staged);
        let written = (|| {
            let mut at = 0usize;
            for file in &pack.files {
                // 只往这个目录里面写
                let inside = !file.path.is_empty()
                    && !file.path.contains(['\\', ':'])
                    && (file.path.split('/')).all(|part| {
                        !part.is_empty() && part != "." && part != ".." && part != ".git"
                    });
                if !inside {
                    return Err(tf!("文件路径无效：{path}", path = file.path.as_str()));
                }
                let target = staged.join(&file.path);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
                }
                let end = at + file.len as usize;
                std::fs::write(&target, &bytes[at..end]).map_err(|err| err.to_string())?;
                if file.exec {
                    set_executable(&target);
                }
                at = end;
            }
            Ok(())
        })();
        if let Err(err) = written {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(err);
        }
        self.place(&plugins, staged, pack.source.clone(), pack.commit.clone())
    }

    /// 看各个另装的插件的来源里有没有新版，记下来（[`Found::newer`]）：git 装的问远端现在的提交，目录
    /// 装的比目录现在的内容。来源访问不了的记成没看成（[`Found::unchecked`]）。结果和上次不一样
    /// 返回 true。
    pub fn check_updates(&self) -> bool {
        let Ok(plugins) = self.plugins_dir() else {
            return false;
        };
        let entries: Vec<(String, Entry)> = (self.file.locked().plugins.iter())
            .filter(|(_, entry)| entry.dev.is_empty() && !entry.source.is_empty())
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        let mut found = BTreeMap::new();
        for (name, entry) in entries {
            // 外层 None 是来源访问不了，里层 None 是没有新版
            let newer = match is_git(&entry.source) {
                true => remote_head(&entry.source).map(|head| {
                    (!entry.commit.is_empty() && head != entry.commit)
                        .then(|| head.chars().take(7).collect::<String>())
                }),
                false => (|| {
                    // 照装的时候那样拷一份出来比（`.git` 不算）
                    let (staged, _) = fetch(&entry.source, &plugins).ok()?;
                    let theirs = digest(&staged);
                    remove_tree(&staged);
                    let ours = digest(&plugins.join(&name)).ok()?;
                    Some((theirs.ok()? != ours).then(String::new))
                })(),
            };
            match newer {
                Some(None) => {}
                Some(newer) => drop(found.insert(name, newer)),
                None => drop(found.insert(name, None)),
            }
        }
        let mut updates = self.updates.locked();
        let changed = *updates != found;
        *updates = found;
        changed
    }

    /// 开发模式：记下 `source` 这个目录，直接运行里面的代码，不用确认。回它的名字。
    pub fn add_dev(&self, source: &str) -> Result<String, String> {
        let dir = std::fs::canonicalize(source.trim())
            .ok()
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| tf!("找不到目录 {path}", path = source.trim()))?;
        let dir = clean_path(&dir);
        let manifest = read_manifest(Path::new(&dir))?;
        if manifest.run.is_empty() {
            return Err(tr("清单未写明如何运行（run）").to_string());
        }
        let plugins = self.plugins_dir()?;
        let mut file = self.file.locked();
        if plugins.join(&manifest.name).exists() || file.plugins.contains_key(&manifest.name) {
            return Err(tf!(
                "插件「{name}」已安装，请先卸载",
                name = manifest.name.as_str()
            ));
        }
        let entry = Entry {
            source: crate::dirs::shown(&dir),
            added: fr_core::store::now_ms(),
            enabled: true,
            dev: dir,
            ..Entry::default()
        };
        file.plugins.insert(manifest.name.clone(), entry);
        self.save(&file);
        Ok(manifest.name)
    }

    /// 照装的时候的来源再取一次。内容变了的要重新确认。
    /// `halt`：换目录之前叫一声，让运行着的先停下（Windows 上它占着的目录改不了名）。
    pub fn update(&self, name: &str, halt: &dyn Fn()) -> Result<(), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        if found.dev {
            return Err(tr("开发模式的插件直接运行目录中的代码，无需更新").to_string());
        }
        if found.source.is_empty() {
            return Err(tr("未记录此插件的来源，请卸载后重新安装").to_string());
        }
        let plugins = self.plugins_dir()?;
        let (staged, commit) = fetch(&found.source, &plugins)?;
        let swapped = (|| {
            let manifest = read_manifest(&staged)?;
            if manifest.name != name {
                return Err(tf!(
                    "来源中的插件已改名为「{manifest}」",
                    manifest = manifest.name.as_str()
                ));
            }
            let old = plugins.join(format!(".{name}.old"));
            let _ = std::fs::remove_dir_all(&old);
            halt();
            std::fs::rename(&found.dir, &old).map_err(|err| err.to_string())?;
            if let Err(err) = std::fs::rename(&staged, &found.dir) {
                let _ = std::fs::rename(&old, &found.dir);
                return Err(err.to_string());
            }
            let _ = std::fs::remove_dir_all(&old);
            Ok(())
        })();
        if let Err(err) = swapped {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(err);
        }
        let mut file = self.file.locked();
        if let Some(entry) = file.plugins.get_mut(name) {
            entry.commit = commit;
        }
        self.save(&file);
        self.updates.locked().remove(name);
        Ok(())
    }

    /// 卸掉：目录删掉（开发模式的只是不再记着，目录不动），记下的、指定它的选择一起去掉。它自己的
    /// 数据目录 `data` 为真才删。
    pub fn remove(&self, name: &str, data: bool) -> Result<(), String> {
        let found = self.one(name).ok_or_else(|| gone(name))?;
        if !found.dev {
            std::fs::remove_dir_all(&found.dir).map_err(|err| err.to_string())?;
        }
        if let Some(dir) = self.data_dir(name) {
            match data {
                true => remove_tree(&dir),
                // 空的不留
                false => drop(std::fs::remove_dir(&dir)),
            }
        }
        let mut file = self.file.locked();
        file.plugins.remove(name);
        unpick(&mut file, name);
        self.save(&file);
        self.digests.locked().remove(name);
        self.updates.locked().remove(name);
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
        let mut file = self.file.locked();
        let entry = file.plugins.entry(name.to_string()).or_default();
        entry.confirmed = found.digest;
        entry.enabled = true;
        self.save(&file);
        Ok(())
    }

    /// 停用：不运行，选的时候当它不在；指定它的选择去掉。
    pub fn disable(&self, name: &str) -> Result<(), String> {
        self.one(name).ok_or_else(|| gone(name))?;
        let mut file = self.file.locked();
        if let Some(entry) = file.plugins.get_mut(name) {
            entry.enabled = false;
        }
        unpick(&mut file, name);
        self.save(&file);
        Ok(())
    }

    /// 各家程序选了谁。
    pub fn picks(&self) -> BTreeMap<String, Picked> {
        self.file.locked().picks.clone()
    }

    /// 指定 `program` 整家（`group` 是空的）或其中一个组由 `plugin` 做；`plugin` 是空的改回自动。
    pub fn pick(&self, program: &str, group: &str, plugin: &str) {
        let mut file = self.file.locked();
        let picked = file.picks.entry(program.to_string()).or_default();
        match (group.is_empty(), plugin.is_empty()) {
            (true, _) => picked.all = plugin.to_string(),
            (false, true) => drop(picked.groups.remove(group)),
            (false, false) => drop(picked.groups.insert(group.into(), plugin.into())),
        }
        if picked.empty() {
            file.picks.remove(program);
        }
        self.save(&file);
    }

    /// 某种后缀的文件指定由谁打开：后缀 → `插件/编号`。
    pub fn openers(&self) -> BTreeMap<String, String> {
        self.file.locked().openers.clone()
    }

    /// 指定后缀 `extension` 的由 `offer` 打开；空的改回自动。
    pub fn set_opener(&self, extension: &str, offer: &str) {
        let mut file = self.file.locked();
        match offer.is_empty() {
            true => drop(file.openers.remove(extension)),
            false => drop(file.openers.insert(extension.into(), offer.into())),
        }
        self.save(&file);
    }
}

fn gone(name: &str) -> String {
    tf!("未安装插件「{name}」", name = name)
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
        Ok(manifest) if manifest.run.is_empty() => {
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
        source: entry.source,
        digest: String::new(),
        added: entry.added,
        dev: true,
        newer: None,
        unchecked: false,
    }
}

/// 开发模式的目录现在的样子：各个文件的大小和改动时刻。依赖、编译结果、样本、版本库不看
/// （`node_modules`、`target`、`samples` 和以 `.` 开头的），不然每次都要走一遍几万个文件。
fn watch_stamp(dir: &Path) -> String {
    fn inner(dir: &Path, sum: &mut (u64, u64, u128)) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || ["node_modules", "target", "samples"].contains(&&*name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                inner(&entry.path(), sum);
                continue;
            }
            let modified = (meta.modified().ok())
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            *sum = (sum.0 + 1, sum.1 + meta.len(), sum.2.max(modified));
        }
    }
    let mut sum = (0, 0, 0);
    inner(dir, &mut sum);
    format!("{}:{}:{}", sum.0, sum.1, sum.2)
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

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && (name.bytes())
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => tf!("目录中没有 {file}", file = MANIFEST),
        _ => tf!("无法读取 {file}：{err}", file = MANIFEST, err = err),
    })?;
    Manifest::parse(&text)
}

fn is_git(source: &str) -> bool {
    ["http://", "https://", "ssh://", "git://", "git@"]
        .iter()
        .any(|prefix| source.starts_with(prefix))
}

/// 记下的来源：目录写成完整的路径。
fn shown_source(source: &str) -> String {
    if is_git(source) {
        return source.to_string();
    }
    (std::fs::canonicalize(source).ok())
        .map(|path| crate::dirs::shown(&clean_path(&path)))
        .unwrap_or_else(|| source.to_string())
}

/// Windows 上 `canonicalize` 给的是 `\\?\C:\…`，去掉前面那一段。
fn clean_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    (text.strip_prefix(r"\\?\").unwrap_or(&text)).to_string()
}

/// 把来源取到 `plugins` 里的一个临时目录（名字以 `.` 开头）。回目录和 git 的提交。
fn fetch(source: &str, plugins: &Path) -> Result<(PathBuf, String), String> {
    let staged = plugins.join(format!(".staged-{}", fr_core::store::now_ms()));
    let _ = std::fs::remove_dir_all(&staged);
    let fetched = match is_git(source) {
        true => clone(source, &staged),
        false => {
            let from = Path::new(source);
            match from.is_dir() {
                true => copy_dir(from, &staged).map(|()| String::new()),
                false => Err(tf!("找不到目录 {path}", path = source)),
            }
        }
    };
    match fetched {
        Ok(commit) => Ok((staged, commit)),
        Err(err) => {
            let _ = std::fs::remove_dir_all(&staged);
            Err(err)
        }
    }
}

/// `git clone --depth 1`，取完去掉 `.git`（目录里的每个文件都算进摘要）。回取下来的提交。
fn clone(url: &str, into: &Path) -> Result<String, String> {
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command.args(args).stdin(std::process::Stdio::null());
        // 不问账号密码：问了没人答
        command.env("GIT_TERMINAL_PROMPT", "0");
        let mut env = Vec::new();
        crate::proxy::add_env(&mut env);
        command.envs(env);
        fr_core::ssh::no_window(&mut command);
        output_within(command, std::time::Duration::from_secs(CLONE_SECS))
    };
    let target = into.to_string_lossy().to_string();
    let out = git(&["clone", "--depth", "1", "--", url, &target])?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let last = text.lines().rev().find(|line| !line.trim().is_empty());
        return Err(tf!(
            "git clone 失败：{err}",
            err = last.unwrap_or("").trim()
        ));
    }
    let head = git(&["-C", &target, "rev-parse", "HEAD"])?;
    let commit = String::from_utf8_lossy(&head.stdout).trim().to_string();
    remove_tree(&into.join(".git"));
    Ok(commit)
}

/// 远端现在的提交（`git ls-remote <地址> HEAD`）；连不上是 None。
fn remote_head(url: &str) -> Option<String> {
    let mut command = std::process::Command::new("git");
    command
        .args(["ls-remote", "--", url, "HEAD"])
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut env = Vec::new();
    crate::proxy::add_env(&mut env);
    command.envs(env);
    fr_core::ssh::no_window(&mut command);
    let out = output_within(command, std::time::Duration::from_secs(REMOTE_SECS)).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let head = text.split_whitespace().next()?;
    (out.status.success() && head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| head.to_string())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) {}

/// 跑完一条命令拿它的输出，最多等 `limit`，到时结束它。
fn output_within(
    mut command: std::process::Command,
    limit: std::time::Duration,
) -> Result<std::process::Output, String> {
    use std::process::Stdio;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|err| tf!("无法运行 git：{err}", err = err))?;
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let out = drain(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let err = drain(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tr("git 未在时限内完成").to_string());
            }
            Err(err) => return Err(err.to_string()),
        }
    };
    Ok(std::process::Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// 删一个目录。git 的对象文件在 Windows 上是只读的，先去掉只读再删。
fn remove_tree(dir: &Path) {
    fn writable(dir: &Path) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                writable(&path);
            } else if meta.permissions().readonly() {
                let mut permissions = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = std::fs::set_permissions(&path, permissions);
            }
        }
    }
    if cfg!(windows) {
        writable(dir);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// 把目录拷过去，`.git` 不拷。链接照原样拷（Windows 上不认，报错）。
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|err| err.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let (path, name) = (entry.path(), entry.file_name());
        if name == ".git" {
            continue;
        }
        let target = to.join(&name);
        let kind = entry.file_type().map_err(|err| err.to_string())?;
        if kind.is_symlink() {
            copy_link(&path, &target)?;
        } else if kind.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> Result<(), String> {
    let target = std::fs::read_link(from).map_err(|err| err.to_string())?;
    std::os::unix::fs::symlink(target, to).map_err(|err| err.to_string())
}

#[cfg(not(unix))]
fn copy_link(from: &Path, _to: &Path) -> Result<(), String> {
    Err(tf!("目录中有链接，无法安装：{path}", path = from.display()))
}

/// 目录里的每一项：相对路径（`/` 分隔）、完整路径、是不是链接。目录本身不算。
fn walk(root: &Path) -> Result<Vec<(String, PathBuf, bool)>, String> {
    fn inner(
        root: &Path,
        dir: &Path,
        out: &mut Vec<(String, PathBuf, bool)>,
    ) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|err| err.to_string())?;
            let relative = (path.strip_prefix(root).unwrap_or(&path))
                .to_string_lossy()
                .replace('\\', "/");
            if kind.is_symlink() {
                out.push((relative, path, true));
            } else if kind.is_dir() {
                inner(root, &path, out)?;
            } else {
                out.push((relative, path, false));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    inner(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

/// 目录的样子：多少项、一共多大、最晚的改动时刻。没变就不用重算摘要。
fn stamp(dir: &Path) -> Result<String, String> {
    let (mut count, mut size, mut latest) = (0u64, 0u64, 0u128);
    for (_, path, _) in walk(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|err| err.to_string())?;
        count += 1;
        size += meta.len();
        let modified = (meta.modified().ok())
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        latest = latest.max(modified);
    }
    Ok(format!("{count}:{size}:{latest}"))
}

/// 整个目录的摘要（SHA-256）：每一项的相对路径和内容，链接算它指向哪。有链接指到目录外面的报错。
pub fn digest(dir: &Path) -> Result<String, String> {
    let root = std::fs::canonicalize(dir).map_err(|err| err.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    for (relative, path, link) in walk(dir)? {
        hasher.update(relative.as_bytes());
        hasher.update([0, link as u8]);
        if link {
            let inside = std::fs::canonicalize(&path).is_ok_and(|real| real.starts_with(&root));
            if !inside {
                return Err(tf!(
                    "目录中有指向外部的链接，无法确认：{path}",
                    path = relative.as_str()
                ));
            }
            let target = std::fs::read_link(&path).map_err(|err| err.to_string())?;
            hasher.update(target.to_string_lossy().as_bytes());
        } else {
            let mut file = std::fs::File::open(&path).map_err(|err| err.to_string())?;
            loop {
                let read = file.read(&mut buffer).map_err(|err| err.to_string())?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
        }
        hasher.update([0]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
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

    #[test]
    fn 装上未确认_确认后启用_文件变了要重新确认() {
        let dir = scratch("confirm");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        let name = store.add(&from.to_string_lossy()).unwrap();
        assert_eq!(name, "pi-fix");
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Unconfirmed);
        assert!(!found.dir.join(".git").exists());
        assert!(found.dir.join("lib/a.js").exists());
        assert!(store.usable("pi-fix").is_err());
        // 再装一次：已经有了
        assert!(store.add(&from.to_string_lossy()).is_err());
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
        store.pick("claude", "", "pi-fix");
        store.pick("claude", "screen", "pi-fix");
        store.pick("codex", "screen", "other");
        store.disable("pi-fix").unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Disabled);
        let picks = store.picks();
        assert!(!picks.contains_key("claude"));
        assert_eq!(picks["codex"].groups["screen"], "other");

        store.remove("pi-fix", false).unwrap();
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
        assert_eq!(store.add_dev(&from.to_string_lossy()).unwrap(), "pi-fix");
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
        assert!(store.add(&from.to_string_lossy()).is_err());
        assert!(store.add_dev(&from.to_string_lossy()).is_err());
        assert!(store.update("pi-fix", &|| ()).is_err());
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
        store.disable("pi-fix").unwrap();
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
        store.remove("pi-fix", true).unwrap();
        assert!(store.one("pi-fix").is_none());
        assert!(from.join("main.js").exists());
        assert!(!data.exists());
        assert_eq!(store.data_size("pi-fix"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 更新照原来的来源再取_内容变了要重新确认() {
        let dir = scratch("update");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        store.add(&from.to_string_lossy()).unwrap();
        let found = store.one("pi-fix").unwrap();
        store.enable("pi-fix", &found.digest).unwrap();
        // 来源没变：更新完还是启用着
        store.update("pi-fix", &|| ()).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().state, State::Enabled);
        std::fs::write(from.join("main.js"), "// 2 changed").unwrap();
        store.update("pi-fix", &|| ()).unwrap();
        let updated = store.one("pi-fix").unwrap();
        assert_eq!(updated.state, State::Changed);
        assert_eq!(
            std::fs::read_to_string(updated.dir.join("main.js")).unwrap(),
            "// 2 changed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 来源变了看得出有新版_更新后不再提示() {
        let dir = scratch("newer");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        store.add(&from.to_string_lossy()).unwrap();
        // 来源没变：没有新版（来源里的 `.git` 不算）
        assert!(!store.check_updates());
        assert_eq!(store.one("pi-fix").unwrap().newer, None);
        std::fs::write(from.join("main.js"), "// 2 changed").unwrap();
        assert!(store.check_updates());
        assert_eq!(store.one("pi-fix").unwrap().newer, Some(String::new()));
        // 再看一次结果一样
        assert!(!store.check_updates());
        store.update("pi-fix", &|| ()).unwrap();
        assert_eq!(store.one("pi-fix").unwrap().newer, None);
        assert!(!store.check_updates());
        // 来源没了：写明没看成，不当成没有新版
        std::fs::rename(&from, dir.join("away")).unwrap();
        assert!(store.check_updates());
        let found = store.one("pi-fix").unwrap();
        assert!(found.unchecked && found.newer.is_none());
        std::fs::rename(dir.join("away"), &from).unwrap();
        assert!(store.check_updates());
        assert!(!store.one("pi-fix").unwrap().unchecked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 打成一份装到另一处_内容一样_未确认_路径往外的不装() {
        let dir = scratch("pack");
        let store = Installed::default();
        store.load(dir.join("home"));
        let from = source(&dir);
        store.add(&from.to_string_lossy()).unwrap();
        let (pack, bytes) = store.export("pi-fix").unwrap();
        let paths: Vec<&str> = pack.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["lib/a.js", "main.js", MANIFEST]);
        // 目录装的：来源不带过去
        assert_eq!((pack.source.as_str(), pack.commit.as_str()), ("", ""));

        let other = Installed::default();
        other.load(dir.join("other"));
        assert_eq!(other.import(&pack, &bytes).unwrap(), "pi-fix");
        let there = other.one("pi-fix").unwrap();
        assert_eq!(there.state, State::Unconfirmed);
        assert_eq!(there.digest, store.one("pi-fix").unwrap().digest);
        assert!(there.source.is_empty());
        // 已经有了的不盖
        assert!(other.import(&pack, &bytes).is_err());

        // 内容不全、路径往外的不装，也不留下东西
        let third = Installed::default();
        third.load(dir.join("third"));
        assert!(third.import(&pack, &bytes[1..]).is_err());
        let mut bad = pack.clone();
        bad.files[0].path = "../out.js".into();
        assert!(third.import(&bad, &bytes).is_err());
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
        assert!(store.add(&from.to_string_lossy()).is_err());
        std::fs::remove_file(from.join(MANIFEST)).unwrap();
        assert!(store.add(&from.to_string_lossy()).is_err());
        assert!(store.add(&dir.join("nowhere").to_string_lossy()).is_err());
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
        store.add(&from.to_string_lossy()).unwrap();
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Unconfirmed);
        std::os::unix::fs::symlink("/etc/hostname", found.dir.join("outside")).unwrap();
        let found = store.one("pi-fix").unwrap();
        assert_eq!(found.state, State::Broken);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
