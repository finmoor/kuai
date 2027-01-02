//! 技能库（规则在 [`fr_core::skills`]）：内容只有一份，在 `~/.kuai/skills/<名称>/`，或者留在用户自己的目录里
//! （[`From::Stay`]）；记录在 `~/.kuai/skill-lib.json`。照开关在各家读的目录里放链接（[`links`]）。
//!
//! 每次改了都整个对齐一遍（[`Lib::settle`]），说几次结果都一样；常驻进程启动时也对一次。放好的链接被人删了、改了，
//! 不抢着改回去，等用户说（[`Lib::mend`]）。
//!
//! 放不了链接的地方（见 [`links::fits`]，还有不认链接的程序）放副本，每个文件单独看：磁盘上的和放的时候一样，才换、
//! 才删；不一样是用户改过的，留着。

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::{Lang, tr};
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::skill::{dir_key, look};
use fr_core::skills::{
    self as api, Add, Adopt, Change, Changes, FILE, Fetch, Fetched, Found, From, Listed, Mend, Own,
    Placed, Reader, Row, Seen, Shelf, Shown, Skill, Source, Switch, Update, method as m,
};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::native::{library, source, tree};
use crate::private::Stored;
use crate::sync::LockExt as _;

mod links;
mod pack;
mod pull;
mod sync;
#[cfg(test)]
mod tests;

/// 下载了还没装的留多久
const STAGED: Duration = Duration::from_secs(1800);
/// 检查、显示的文字文件最多多大
const TEXT: u64 = 1 << 20;

/// 存着的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    skills: Vec<Skill>,
    /// 插件自带的（`插件/编号`）关给了哪几家：插件停用、卸载以后还记着
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    plugin_off: BTreeMap<String, BTreeSet<String>>,
    /// 见过装着的几家程序
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    met: BTreeSet<String>,
    /// 自动加入新增的几个来源，各自已经见过哪些：不在里面的才是新增的
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    known: BTreeMap<String, BTreeSet<String>>,
    /// 移除了、技能还留着的来源：不再查更新
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    left: BTreeSet<String>,
}

/// 从外面要的几样。
pub struct Around {
    /// 读技能的几家：编号、名称、装没装、读哪几处（每套配置一条）、推不出来的原因
    pub programs: Box<dyn Fn() -> Vec<Known> + Send + Sync>,
    /// kuai 技能的正文
    pub builtin: Box<dyn Fn() -> String + Send + Sync>,
    /// 用着的插件自带的：插件、编号、在哪个目录
    pub offers: Box<dyn Fn() -> Vec<(String, String, PathBuf)> + Send + Sync>,
    /// 这个技能目录里以前装的 kuai 技能由技能库接着管
    pub took: Box<dyn Fn(&Path) + Send + Sync>,
    /// 库里的变了：同步给别的主机，叫开着的页面重读
    pub changed: Box<dyn Fn() + Send + Sync>,
    /// 名单上的来源
    pub sources: Box<dyn Sources>,
}

/// 名单上的来源（[`fr_core::source`]）里和技能有关的几件事。
pub trait Sources: Send + Sync {
    /// `url` 里现在有哪些，重新读一遍；不在名单上的是 None
    fn list(&self, url: &str) -> Option<Vec<Listed>>;
    /// 取一个，放在 `beside` 里的一边；不在名单上、里面没有的是 None
    fn take(
        &self,
        url: &str,
        name: &str,
        beside: &Path,
    ) -> Option<Result<(source::Staged, Listed), String>>;
    /// 名单上的文件夹
    fn folders(&self) -> Vec<String>;
    /// 名单上的 `url` 怎么登录：git 用的、网站要的请求头；不在名单上的是 None
    fn login(&self, url: &str) -> Option<(String, library::Header)>;
    /// 自动加入新增的几个来源，和里面现在有哪些；没读成的是 None
    fn auto(&self) -> Vec<(String, Option<Vec<Listed>>)>;
    /// 把一个文件夹加进名单，以后新增的自动加入
    fn follow(&self, dir: &Path) -> Result<(), String>;
    /// 这台主机上仓库 `url` 的工作副本
    fn copy_of(&self, url: &str) -> Option<PathBuf>;
}

#[derive(Debug, Clone, Default)]
pub struct Known {
    pub id: String,
    pub name: String,
    pub there: bool,
    pub places: Vec<Vec<PathBuf>>,
    pub error: String,
    /// 不认链接，要放副本
    pub copies: bool,
}

/// 下载好、等着装的。
struct Stage {
    from: Staging,
    /// 名称 → 在里面的哪个目录
    found: BTreeMap<String, PathBuf>,
    until: Instant,
}

enum Staging {
    Git {
        staged: source::Staged,
        url: String,
        branch: String,
        /// 取来的就是这一个技能：它在仓库里的哪个目录
        under: Option<String>,
    },
    Site {
        staged: source::Staged,
        url: String,
        digest: String,
    },
    Dir,
}

pub struct Lib {
    root: PathBuf,
    kept: Mutex<Stored<Kept>>,
    stages: Mutex<BTreeMap<String, Stage>>,
    /// 别的主机加的，正在取正文
    taking: Mutex<BTreeMap<String, sync::Taking>>,
    /// 别的主机给的正文
    packs: Mutex<pack::Packs>,
    /// 谁都能改的几个，上次看时的样子（[`tree::stamp`]）：没变的不用重算散列
    stamps: Mutex<BTreeMap<String, String>>,
    /// 留在原处的几个所在的仓库，上次问时的样子（[`pull::refs`]）
    repos: Mutex<BTreeMap<PathBuf, String>>,
    /// 放、收一个一个来
    settling: Mutex<()>,
    /// 上次去各个来源看有没有新的是什么时候
    pulled: Mutex<Option<Instant>>,
    around: Around,
}

static LIB: OnceLock<Arc<Lib>> = OnceLock::new();

/// 隔多久看一次有没有后来才装上的程序
const LOOK: Duration = Duration::from_secs(60);

pub fn start(lib: Arc<Lib>) {
    if LIB.set(lib.clone()).is_ok() {
        std::thread::spawn(move || {
            lib.settle();
            // 五家以外的目录里装的 kuai 技能，照旧换成这一版
            crate::skill::refresh();
            loop {
                std::thread::sleep(LOOK);
                lib.keep_up();
                lib.pull();
            }
        });
    }
}

pub fn lib() -> Option<Arc<Lib>> {
    LIB.get().cloned()
}

fn refuse(code: ErrorCode, why: impl Into<String>) -> anyhow::Error {
    ApiError::new(code, why.into()).into()
}

fn gone() -> anyhow::Error {
    refuse(ErrorCode::NotFound, tr("此技能已不存在"))
}

fn sum(bytes: &[u8]) -> String {
    let sum = Sha256::digest(bytes);
    sum[..12].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 目录里各个文件的散列。只认普通文件；有链接、读不了的是 Err。
fn sums(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    for item in tree::walk(dir, false)? {
        if item.kind != tree::Kind::File {
            return Err(tf!("包含链接：{path}", path = item.relative));
        }
        let bytes = std::fs::read(&item.path).map_err(|err| err.to_string())?;
        found.insert(item.relative, sum(&bytes));
    }
    Ok(found)
}

/// 库里的正文现在的散列：程序运行时留下的（`.venv` 这些）不算，`known` 里有的照算。
fn sums_now(
    dir: &Path,
    known: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    for item in tree::walk(dir, false)? {
        if pack::litter(&item.relative) && !known.contains_key(&item.relative) {
            continue;
        }
        if item.kind != tree::Kind::File {
            return Err(tf!("包含链接：{path}", path = item.relative));
        }
        let bytes = std::fs::read(&item.path).map_err(|err| err.to_string())?;
        found.insert(item.relative, sum(&bytes));
    }
    Ok(found)
}

/// `dir` 里的 `file` 就是 `files` 里记着的那一份。
fn is_same(files: &BTreeMap<String, String>, dir: &Path, file: &str) -> bool {
    (files.get(file)).is_some_and(|sum| sum_at(dir, file).as_ref() == Some(sum))
}

/// 下载来的这些文件用不了的原因：有链接、文件名写不了、太大。
fn unfit(dir: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    for item in tree::walk(dir, false)? {
        if item.kind != tree::Kind::File {
            return Err(tf!("包含链接：{path}", path = item.relative));
        }
        let size = std::fs::metadata(&item.path).map_or(0, |meta| meta.len());
        files.push((item.relative, size));
    }
    api::unfit(&files).map_or(Ok(()), Err)
}

/// 一个文件现在的散列；没有、不是普通文件的是 None。
fn sum_at(dir: &Path, file: &str) -> Option<String> {
    let bytes = tree::bytes(dir, file, api::FILE_MOST).ok()?;
    Some(sum(&bytes))
}

/// `dir` 从主目录往下有一级是链接：里面的在别的地方，可能是用户自己的仓库。
fn aside(dir: &Path) -> bool {
    let home = crate::dirs::home_dir();
    (dir.ancestors())
        .take_while(|at| *at != home && at.parent().is_some())
        .any(is_link)
}

fn is_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        // FILE_ATTRIBUTE_REPARSE_POINT
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// 把 `from` 里的 `file` 拷到 `to` 里：先写在旁边再换上去。
fn put(from: &Path, to: &Path, file: &str) -> std::io::Result<()> {
    let (source, target) = (from.join(file), to.join(file));
    let dir = target.parent().unwrap_or(to);
    std::fs::create_dir_all(dir)?;
    let temp = target.with_file_name(format!(".kuai-{}.tmp", std::process::id()));
    std::fs::copy(&source, &temp)?;
    if tree::executable(&source) {
        tree::set_executable(&temp);
    }
    std::fs::rename(&temp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// 去掉空了的目录，从里往外。
fn prune(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    for one in list.flatten() {
        if one.file_type().is_ok_and(|kind| kind.is_dir()) && !is_link(&one.path()) {
            prune(&one.path());
        }
    }
    // 不空的删不掉
    let _ = std::fs::remove_dir(dir);
}

/// 来源里会有新版的：留一份原样。
fn renews(from: &From) -> bool {
    matches!(
        from,
        From::Git { .. } | From::Site { .. } | From::Plugin { .. }
    )
}

/// 哪几个技能目录要放副本：读它的几家里有不认链接的。
fn copies(known: &[Known]) -> BTreeSet<String> {
    (known.iter())
        .filter(|one| one.copies && one.there)
        .flat_map(|one| one.places.iter().flatten())
        .map(|dir| dir_key(dir))
        .collect()
}

/// 一处放成什么样了。
#[derive(Debug, Default, PartialEq, Eq)]
struct Laid {
    /// 用户改过
    changed: bool,
    /// 有别人放的同名技能
    blocked: bool,
    /// 放好的链接被人删了、改了指向
    lost: bool,
    error: String,
}

impl Lib {
    pub fn new(root: PathBuf, around: Around) -> Arc<Lib> {
        // 上次没装完的
        let staging = root.join("skills-new");
        tree::remove(&staging);
        Arc::new(Lib {
            kept: Mutex::new(Stored::open(root.join("skill-lib.json"))),
            stages: Mutex::default(),
            taking: Mutex::default(),
            packs: Mutex::default(),
            stamps: Mutex::default(),
            repos: Mutex::default(),
            settling: Mutex::default(),
            pulled: Mutex::default(),
            root,
            around,
        })
    }

    /// 移到 Kuai 的放在这里。
    fn home(&self, name: &str) -> PathBuf {
        self.root.join("skills").join(name)
    }

    /// 来源里的原样。正文就一份、谁都能改：改没改过、更新时留哪些，和它比。
    fn base(&self, name: &str) -> PathBuf {
        self.root.join("skill-base").join(name)
    }

    /// 正文在哪。
    fn body(&self, skill: &Skill) -> PathBuf {
        match &skill.from {
            From::Stay { path, .. } => PathBuf::from(crate::dirs::real(path)),
            _ => self.home(&skill.name),
        }
    }

    fn readers(&self, known: &[Known]) -> (Vec<Reader>, BTreeMap<String, PathBuf>) {
        let mut paths = BTreeMap::new();
        let mut readers: Vec<Reader> = Vec::new();
        // 装过的一直算装着：一时认不出来（PATH 还没读到）的，放好的不撤掉
        let met = {
            let mut kept = self.kept.locked();
            let there = known.iter().filter(|one| one.there);
            let fresh: Vec<String> = there
                .filter(|one| !kept.get().met.contains(&one.id))
                .map(|one| one.id.clone())
                .collect();
            if !fresh.is_empty() {
                kept.apply(|kept| kept.met.extend(fresh));
            }
            kept.get().met.clone()
        };
        for one in known.iter().filter(|one| met.contains(&one.id)) {
            for dirs in &one.places {
                let mut keys: Vec<String> = Vec::new();
                for dir in dirs {
                    let key = dir_key(dir);
                    // 几家用链接共用一个的，记真正在的那处
                    match paths.entry(key.clone()) {
                        Entry::Vacant(empty) => drop(empty.insert(dir.clone())),
                        Entry::Occupied(mut old) if aside(old.get()) && !aside(dir) => {
                            old.insert(dir.clone());
                        }
                        Entry::Occupied(_) => {}
                    }
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                let reader = Reader {
                    id: one.id.clone(),
                    dirs: keys,
                };
                if !readers.contains(&reader) {
                    readers.push(reader);
                }
            }
        }
        (readers, paths)
    }

    /// 随 Kuai 提供的那个的正文换成这一版的。头一次：以前装过的几家照旧开着，没装过的不替用户装上。
    fn renew_builtin(&self, readers: &[Reader], paths: &BTreeMap<String, PathBuf>) {
        let text = (self.around.builtin)();
        let (_, about) = api::head(&text);
        let home = self.home(api::BUILTIN);
        let files = BTreeMap::from([(FILE.to_string(), sum(text.as_bytes()))]);
        let same = sums_now(&home, &files).is_ok_and(|now| now == files);
        if !same {
            let wrote = std::fs::create_dir_all(&home)
                .and_then(|()| std::fs::write(home.join(FILE), &text));
            if let Err(err) = wrote {
                return crate::daemon::log(&format!("Cannot write {}: {err}", home.display()));
            }
        }
        let had = |dir: &Path| look(dir, |_| String::new()).1.is_some();
        self.kept.locked().apply(|kept| {
            match kept.skills.iter_mut().find(|one| one.name == api::BUILTIN) {
                Some(one) => {
                    (one.about, one.files, one.from) = (about, files, From::Builtin);
                }
                None => {
                    let on: BTreeSet<&str> = (readers.iter())
                        .filter(|one| {
                            (one.dirs.first())
                                .and_then(|key| paths.get(key))
                                .is_some_and(|dir| had(dir))
                        })
                        .map(|one| one.id.as_str())
                        .collect();
                    let off = Program::all()
                        .map(|one| one.id)
                        .filter(|id| !on.contains(id));
                    kept.skills.insert(
                        0,
                        Skill {
                            name: api::BUILTIN.into(),
                            about,
                            files,
                            off: off.map(str::to_string).collect(),
                            ..Skill::default()
                        },
                    );
                }
            }
        });
    }

    /// 插件自带的照插件现在的来：新的、变了的拷进库，插件停用、卸载了的收回。
    fn renew_offers(&self) {
        let mut there = BTreeSet::new();
        for (plugin, id, dir) in (self.around.offers)() {
            let from = From::Plugin {
                plugin: plugin.clone(),
                id: id.clone(),
            };
            let seen = self.seen_in(&dir, &dir, &[]);
            let old = {
                let mut kept = self.kept.locked();
                let mut skills = kept.get().skills.iter();
                skills.find(|one| one.name == seen.name).cloned()
            };
            let why = match &old {
                _ if !seen.bad.is_empty() => seen.bad.clone(),
                Some(old) if old.from != from => {
                    tf!("已有同名技能 {name}", name = seen.name.as_str())
                }
                _ => String::new(),
            };
            let laid = match why.is_empty() {
                true => sums(&dir).map_err(|why| refuse(ErrorCode::Failed, why)),
                false => Err(refuse(ErrorCode::Failed, why)),
            }
            .and_then(|files| {
                if old.as_ref().is_none_or(|old| old.files != files) {
                    let was = old.as_ref().map(|old| &old.files);
                    self.store(&seen.name, &dir, &files, true, (was, &[]))?;
                }
                self.kept.locked().change(|kept| {
                    let key = format!("{plugin}/{id}");
                    match kept.skills.iter_mut().find(|one| one.name == seen.name) {
                        Some(one) => (one.about, one.files) = (seen.about.clone(), files),
                        None => kept.skills.push(Skill {
                            name: seen.name.clone(),
                            about: seen.about.clone(),
                            off: kept.plugin_off.get(&key).cloned().unwrap_or_default(),
                            from: from.clone(),
                            files,
                            ..Skill::default()
                        }),
                    }
                })
            });
            match laid {
                Ok(()) => {
                    there.insert(seen.name);
                }
                Err(err) => crate::daemon::log(&format!("Skill {plugin}/{id}: {err:#}")),
            }
        }
        let gone: Vec<Skill> = {
            let mut kept = self.kept.locked();
            let skills = kept.get().skills.iter();
            skills
                .filter(|one| matches!(one.from, From::Plugin { .. }) && !there.contains(&one.name))
                .cloned()
                .collect()
        };
        for skill in gone {
            for old in &skill.placed {
                self.withdraw(&skill, old);
            }
            let From::Plugin { plugin, id } = &skill.from else {
                continue;
            };
            self.kept.locked().apply(|kept| {
                kept.skills.retain(|one| one.name != skill.name);
                let key = format!("{plugin}/{id}");
                match skill.off.is_empty() {
                    true => kept.plugin_off.remove(&key),
                    false => kept.plugin_off.insert(key, skill.off.clone()),
                };
            });
            tree::remove(&self.home(&skill.name));
            tree::remove(&self.base(&skill.name));
        }
    }

    /// 留在原处的、从文件夹拷来的谁都能改，没有来源可比：照现在的内容记下说明和散列。没了的不动，等用户说。
    /// 回有没有变了的。
    fn renew_loose(&self) -> bool {
        let stays: Vec<Skill> = {
            let mut kept = self.kept.locked();
            let all = kept.get().skills.iter();
            all.filter(|one| matches!(one.from, From::Stay { .. } | From::Dir { .. }))
                .cloned()
                .collect()
        };
        let mut fresh = BTreeMap::new();
        let mut stamps = BTreeMap::new();
        for skill in stays {
            let body = self.body(&skill);
            let Ok(stamp) = tree::stamp(&body) else {
                continue;
            };
            let known = format!("{}|{stamp}", skill.digest());
            let same = self.stamps.locked().get(&skill.name) == Some(&known);
            if same {
                stamps.insert(skill.name, known);
                continue;
            }
            let files = sums_now(&body, &skill.files);
            let (Ok(text), Ok(files)) = (tree::read(&body, FILE, TEXT), files) else {
                continue;
            };
            let about = api::head(&text).1;
            match (&about, &files) == (&skill.about, &skill.files) {
                true => drop(stamps.insert(skill.name, known)),
                false => drop(fresh.insert(skill.name, (about, files))),
            }
        }
        *self.stamps.locked() = stamps;
        if fresh.is_empty() {
            return false;
        }
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                if let Some((about, files)) = fresh.remove(&skill.name) {
                    (skill.about, skill.files) = (about, files);
                }
            }
        });
        true
    }

    /// 留在原处的：所在的仓库推送、取回过的，重新看别的主机取不取得到。回有没有变了的。
    fn renew_stays(&self) -> bool {
        let skills = self.kept.locked().get().skills.clone();
        let mut repos: BTreeMap<PathBuf, Vec<Skill>> = BTreeMap::new();
        for skill in skills {
            let stays = matches!(skill.from, From::Stay { .. });
            if let Some(top) = stays.then(|| pull::top(&self.body(&skill))).flatten() {
                repos.entry(top).or_default().push(skill);
            }
        }
        let mut fresh = BTreeMap::new();
        for (top, skills) in repos {
            let refs = pull::refs(&top);
            if self.repos.locked().get(&top) == Some(&refs) {
                continue;
            }
            let dirs: Vec<PathBuf> = skills.iter().map(|skill| self.body(skill)).collect();
            let Some(spots) = pull::spots(&top, &dirs) else {
                continue;
            };
            for (skill, spot) in skills.into_iter().zip(spots) {
                if let Some(now) = pull::turned(&skill.from, spot) {
                    fresh.insert(skill.name, (skill.from, now));
                }
            }
            self.repos.locked().insert(top, refs);
        }
        if fresh.is_empty() {
            return false;
        }
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                match fresh.remove(&skill.name) {
                    Some((was, now)) if skill.from == was => skill.from = now,
                    _ => {}
                }
            }
        });
        true
    }

    /// 以前装的没留原样：没改过的补一份。
    fn fill_bases(&self) {
        let skills = self.kept.locked().get().skills.clone();
        for skill in skills.iter().filter(|one| renews(&one.from)) {
            let (home, base) = (self.home(&skill.name), self.base(&skill.name));
            if base.is_dir() || sums_now(&home, &skill.files).as_ref() != Ok(&skill.files) {
                continue;
            }
            if let Err(err) = self.place(&home, &skill.files, &base) {
                crate::daemon::log(&format!("Cannot keep a copy of {}: {err:#}", skill.name));
            }
        }
    }

    /// 放出去照正文现在的样子：散列换成它的。正文读不了的照记着的。
    fn as_is(&self, skill: &Skill) -> Skill {
        Skill {
            files: (sums_now(&self.body(skill), &skill.files))
                .unwrap_or_else(|_| skill.files.clone()),
            ..skill.clone()
        }
    }

    /// 正文里用户改过的：来源里的和现在不一样的，和自己加的。没有来源可比的是空的。
    fn edited(&self, skill: &Skill) -> Vec<String> {
        if !renews(&skill.from) {
            return Vec::new();
        }
        let body = self.body(skill);
        let Ok(now) = sums_now(&body, &skill.files) else {
            let files = skill.files.keys();
            return files
                .filter(|file| !is_same(&skill.files, &body, file))
                .cloned()
                .collect();
        };
        let gone = skill.files.keys().filter(|file| !now.contains_key(*file));
        let other = (now.iter()).filter(|(file, sum)| skill.files.get(*file) != Some(*sum));
        gone.chain(other.map(|(file, _)| file)).cloned().collect()
    }

    /// 正文本来就在哪几个技能目录里：不用再放，那几家关不掉。
    fn fixed(&self, skill: &Skill, paths: &BTreeMap<String, PathBuf>) -> Vec<String> {
        let From::Stay { .. } = skill.from else {
            return Vec::new();
        };
        let body = self.body(skill);
        (paths.iter())
            .filter(|(_, dir)| {
                links::look(&dir.join(&skill.name), &body) == links::At::Here { link: false }
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// 要放进哪几个目录，正文本来就在的也算。
    fn wanted(
        &self,
        skill: &Skill,
        readers: &[Reader],
        paths: &BTreeMap<String, PathBuf>,
    ) -> Vec<String> {
        let on = |id: &str| skill.asked.is_none() && !skill.off.contains(id);
        api::plan(readers, &on, self.fixed(skill, paths))
    }

    /// 照清单、开关把各处对齐。
    pub fn settle(&self) {
        let _one = self.settling.locked();
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        self.renew_builtin(&readers, &paths);
        self.renew_offers();
        self.renew_loose();
        self.fill_bases();
        let copies = copies(&known);
        let kept = self.kept.locked().get().clone();
        let mut done: BTreeMap<String, Vec<Placed>> = BTreeMap::new();
        for skill in &kept.skills {
            let skill = &self.as_is(skill);
            let wanted: Vec<PathBuf> = (self.wanted(skill, &readers, &paths).iter())
                .filter_map(|key| paths.get(key).cloned())
                .collect();
            let keys: BTreeSet<String> = wanted.iter().map(|dir| dir_key(dir)).collect();
            if skill.from == From::Builtin {
                for (_, dir) in paths.iter().filter(|(key, _)| !keys.contains(*key)) {
                    self.take_over(dir);
                }
            }
            let mut placed = Vec::new();
            for old in &skill.placed {
                if !keys.contains(&dir_key(Path::new(&old.dir))) {
                    self.withdraw(skill, old);
                }
            }
            for dir in wanted {
                let key = dir_key(&dir);
                let old = skill
                    .placed
                    .iter()
                    .find(|one| dir_key(Path::new(&one.dir)) == key);
                let (laid, now) = self.lay(skill, &dir, old, &[], !copies.contains(&key));
                if !laid.error.is_empty() {
                    crate::daemon::log(&format!(
                        "Skill {} in {}: {}",
                        skill.name,
                        dir.display(),
                        laid.error
                    ));
                }
                placed.extend(now);
            }
            done.insert(skill.name.clone(), placed);
        }
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                if let Some(placed) = done.remove(&skill.name) {
                    skill.placed = placed;
                }
            }
        });
    }

    /// 有该放、还没放的（后来才装上的程序），副本旧了的，就放；正文有人改过的、刚推送的告诉别的主机。
    fn keep_up(&self) {
        let renewed = [self.renew_loose(), self.renew_stays()];
        if renewed.contains(&true) {
            (self.around.changed)();
        }
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        let kept = self.kept.locked().get().clone();
        let missing = kept.skills.iter().any(|skill| {
            let placed =
                |key: &str| (skill.placed.iter()).any(|one| dir_key(Path::new(&one.dir)) == key);
            (self.wanted(skill, &readers, &paths).iter())
                .filter(|key| !placed(key))
                .filter_map(|key| paths.get(key))
                .any(|dir| dir.join(&skill.name).symlink_metadata().is_err())
                || (skill.placed.iter().any(|one| !one.link) && {
                    let now = self.as_is(skill).files;
                    (skill.placed.iter()).any(|one| !one.link && one.files != now)
                })
        });
        if missing {
            self.settle();
        }
    }

    /// 把一个技能放进技能目录 `dir`。`old` 是上次放的；`take`：用户改过、答应换成库里的文件；`link`：那里认链接。
    fn lay(
        &self,
        skill: &Skill,
        dir: &Path,
        old: Option<&Placed>,
        take: &[String],
        link: bool,
    ) -> (Laid, Option<Placed>) {
        use links::At;
        let (home, target) = (self.body(skill), dir.join(&skill.name));
        let blocked = Laid {
            blocked: true,
            ..Laid::default()
        };
        let linked = Placed {
            dir: fr_core::dir::show(dir),
            link: true,
            ..Placed::default()
        };
        let was = old.is_some_and(|old| old.link);
        let now = links::look(&target, &home);
        match now {
            At::Here { .. } => return (Laid::default(), Some(linked)),
            At::None | At::Away | At::Dead { ours: false } if was => {
                let lost = Laid {
                    lost: true,
                    ..Laid::default()
                };
                return (lost, old.cloned());
            }
            // 正文没了，链接还在：正文回来照样能用
            At::Dead { ours: true } => return (Laid::default(), Some(linked)),
            At::Away | At::Dead { .. } => return (blocked, None),
            At::None | At::Real => {}
        }
        if link && links::fits(dir, &home) && self.clear(skill, dir, old) {
            match links::make(&home, &target) {
                Ok(()) => return (Laid::default(), Some(linked)),
                Err(err) => crate::daemon::log(&format!(
                    "Cannot link {}, copying instead: {err}",
                    target.display()
                )),
            }
        }
        let there = target.is_dir();
        if old.is_none() && there {
            // 不是我们放的：一模一样的认下来，以前装的 kuai 技能接过来，别的不碰
            let same = skill
                .files
                .iter()
                .all(|(file, sum)| sum_at(&target, file).as_ref() == Some(sum));
            let ours = skill.from == From::Builtin && look(dir, |_| String::new()).1.is_some();
            let empty = std::fs::read_dir(&target).is_ok_and(|mut list| list.next().is_none());
            if !same && !ours && !empty {
                return (blocked, None);
            }
            if !same && !empty && !self.back_up(&skill.name, &target, &[FILE.to_string()]) {
                return (blocked, None);
            }
            if ours {
                let _ = std::fs::remove_file(target.join(fr_core::skill::MARKER));
                (self.around.took)(dir);
            }
            if !same && !empty {
                let _ = std::fs::remove_file(target.join(FILE));
            }
        }
        // 整个被用户删了的不装回去？开关还开着，就是要：照放
        let before = old
            .filter(|_| there)
            .map(|old| old.files.clone())
            .unwrap_or_default();
        let (changed, error) =
            self.spread(&skill.name, &home, &target, &skill.files, (&before, take));
        let laid = Laid {
            changed,
            error,
            ..Laid::default()
        };
        let placed = Placed {
            dir: fr_core::dir::show(dir),
            files: skill.files.clone(),
            link: false,
        };
        (laid, Some(placed))
    }

    /// 把 `from` 里的 `files` 铺到 `to`。`was` 是上次铺的，照它认用户改过、删掉的：留着，`take` 里的备份了再换。
    /// 回有没有留着的、写不进去的原因。
    fn spread(
        &self,
        name: &str,
        from: &Path,
        to: &Path,
        files: &BTreeMap<String, String>,
        (was, take): (&BTreeMap<String, String>, &[String]),
    ) -> (bool, String) {
        let mut error = String::new();
        let mut changed = false;
        for (file, sum) in files {
            let now = sum_at(to, file);
            if now.as_ref() == Some(sum) {
                continue;
            }
            // 没有的：以前也没放过的才放，放过又没了的是用户删的
            let ours = match &now {
                Some(now) => was.get(file) == Some(now),
                None => {
                    !was.contains_key(file) && std::fs::symlink_metadata(to.join(file)).is_err()
                }
            };
            if !ours && !take.contains(file) {
                changed = true;
                continue;
            }
            if !ours && now.is_some() && !self.back_up(name, to, std::slice::from_ref(file)) {
                changed = true;
                error = tr("无法备份原有技能").into();
                continue;
            }
            if let Err(err) = put(from, to, file)
                && error.is_empty()
            {
                error = tf!("无法写入 {path}：{err}", path = to.display(), err = err);
            }
        }
        for (file, sum) in was {
            if !files.contains_key(file) && sum_at(to, file).as_ref() == Some(sum) {
                let _ = std::fs::remove_file(to.join(file));
            }
        }
        (changed, error)
    }

    /// 腾出 `dir` 里放链接的位置：空的、和放的时候（没放过的和库里）一模一样的，才腾。以前装的 kuai 技能备份了再腾。
    fn clear(&self, skill: &Skill, dir: &Path, old: Option<&Placed>) -> bool {
        let target = dir.join(&skill.name);
        if std::fs::symlink_metadata(&target).is_err() {
            return true;
        }
        if skill.from == From::Builtin {
            self.take_over(dir);
        }
        let Ok(items) = tree::walk(&target, false) else {
            return false;
        };
        let files = old.map_or(&skill.files, |old| &old.files);
        let same = (items.iter()).all(|item| is_same(files, &target, &item.relative));
        if !same || target.join(".git").exists() {
            return false;
        }
        for item in &items {
            let _ = std::fs::remove_file(&item.path);
        }
        prune(&target);
        std::fs::symlink_metadata(&target).is_err()
    }

    /// 以前装的 kuai 技能，这一处不用再放了：没动过的删掉，不然那一家会看到两份。
    fn take_over(&self, dir: &Path) {
        let target = dir.join(api::BUILTIN);
        if look(dir, |_| String::new()).1.is_none() || is_link(&target) {
            return;
        }
        if !self.back_up(api::BUILTIN, &target, &[FILE.to_string()]) {
            return;
        }
        for file in [FILE, fr_core::skill::MARKER] {
            let _ = std::fs::remove_file(target.join(file));
        }
        prune(&target);
        (self.around.took)(dir);
    }

    /// 收回放出去的一处：链接只删链接，指到别处去了的不是我们的；副本里用户改过、加进去的先备份。
    fn withdraw(&self, skill: &Skill, old: &Placed) {
        use links::At;
        let name = skill.name.as_str();
        let target = Path::new(&old.dir).join(name);
        match links::look(&target, &self.body(skill)) {
            At::Here { link: true } | At::Dead { ours: true } => {
                if let Err(err) = links::cut(&target) {
                    crate::daemon::log(&format!("Cannot remove {}: {err}", target.display()));
                }
                return;
            }
            At::Real if !old.link => {}
            // 正文本来就在这里的不碰
            _ => return,
        }
        let items = tree::walk(&target, false).unwrap_or_default();
        let own: Vec<String> = (items.iter())
            .filter(|item| !is_same(&old.files, &target, &item.relative))
            .filter(|item| !pack::litter(&item.relative))
            .map(|item| item.relative.clone())
            .collect();
        if !own.is_empty() && !self.back_up(name, &target, &own) {
            // 没备份成的留着
            for file in old.files.keys().filter(|file| !own.contains(file)) {
                let _ = std::fs::remove_file(target.join(file));
            }
            return prune(&target);
        }
        for item in &items {
            let _ = std::fs::remove_file(&item.path);
        }
        prune(&target);
    }

    /// 把 `dir` 里的几个文件拷一份到 `~/.kuai/backups/skills/<时间>/<名称>/`。
    fn back_up(&self, name: &str, dir: &Path, files: &[String]) -> bool {
        let at = self
            .root
            .join("backups/skills")
            .join(fr_core::store::now_ms().to_string())
            .join(name);
        let copy = |file: &String| -> std::io::Result<()> {
            let to = at.join(file);
            std::fs::create_dir_all(to.parent().unwrap_or(&at))?;
            std::fs::copy(dir.join(file), to).map(drop)
        };
        let done = files.iter().map(copy).all(|done| done.is_ok());
        crate::daemon::log(&format!(
            "Backed up {} file(s) of skill {name} to {}",
            files.len(),
            at.display()
        ));
        done
    }

    // ---------- 清单 ----------

    /// 给插件看的清单（`host.skill.list`）。
    pub fn told(&self) -> Vec<fr_plugin::proto::HostOwned> {
        let skills = self.kept.locked().get().skills.clone();
        (skills.into_iter().filter(|one| one.asked.is_none()))
            .map(|one| fr_plugin::proto::HostOwned {
                id: one.name.clone(),
                name: one.name,
                about: one.about,
                plugin: match one.from {
                    From::Plugin { plugin, .. } => plugin,
                    _ => String::new(),
                },
                off: one.off.into_iter().collect(),
            })
            .collect()
    }

    pub fn shelf(&self) -> Shelf {
        self.keep_up();
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        let kept = self.kept.locked().get().clone();
        let mut placed_all: BTreeSet<String> = BTreeSet::new();
        let mut skills = Vec::new();
        for skill in kept.skills {
            let at = |dir: &str| Path::new(dir).join(&skill.name);
            let body = self.body(&skill);
            // 放好的链接被人动过的几处，不算看得到
            let mut lost: BTreeMap<String, Seen> = BTreeMap::new();
            for one in skill.placed.iter().filter(|one| one.link) {
                let now = match links::look(&at(&one.dir), &body) {
                    links::At::Here { .. } | links::At::Dead { ours: true } => continue,
                    links::At::None => Seen::Gone,
                    _ => Seen::Moved,
                };
                lost.insert(dir_key(Path::new(&one.dir)), now);
            }
            let there: Vec<&Placed> = (skill.placed.iter())
                .filter(|one| !lost.contains_key(&dir_key(Path::new(&one.dir))))
                .collect();
            let spots: BTreeSet<String> =
                (there.iter()).map(|one| dir_key(&at(&one.dir))).collect();
            // 放了的几处；那里是个链接、指到放了的一处的（几套配置共用一份），也算放了
            let keys: Vec<String> = (there.iter())
                .map(|one| dir_key(Path::new(&one.dir)))
                .chain((paths.iter()).filter_map(|(key, dir)| {
                    let target = dir.join(&skill.name);
                    (is_link(&target) && spots.contains(&dir_key(&target))).then(|| key.clone())
                }))
                .collect();
            placed_all.extend(spots);
            let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
            let fixed = self.fixed(&skill, &paths);
            for reader in &readers {
                let on = skill.asked.is_none() && !skill.off.contains(&reader.id);
                let now = match reader.dirs.iter().find_map(|dir| lost.get(dir)) {
                    _ if reader.dirs.iter().any(|dir| fixed.contains(dir)) => Seen::Fixed,
                    Some(lost) if on => lost.clone(),
                    _ => api::seen(&readers, reader, on, &keys),
                };
                // 几套配置里有一套没放成的，写没放成的
                let bad = matches!(now, Seen::Blocked | Seen::Gone | Seen::Moved);
                let worse = bad || !seen.contains_key(&reader.id);
                if worse {
                    seen.insert(reader.id.clone(), now);
                }
            }
            let copies = (skill.placed.iter())
                .filter(|one| !one.link)
                .filter(|one| {
                    let target = at(&one.dir);
                    (one.files.iter())
                        .any(|(file, sum)| sum_at(&target, file).as_ref() != Some(sum))
                })
                .map(|one| at(&one.dir));
            let own = (!self.edited(&skill).is_empty()).then(|| body.clone());
            let changed = (own.into_iter().chain(copies))
                .map(|at| crate::dirs::shown(&at.to_string_lossy()))
                .collect();
            let blocked = (self.wanted(&skill, &readers, &paths).iter())
                .filter(|key| !keys.contains(key) && !lost.contains_key(*key))
                .filter_map(|key| paths.get(key))
                .map(|dir| crate::dirs::shown(&dir.join(&skill.name).to_string_lossy()))
                .collect();
            skills.push(Row {
                digest: skill.digest(),
                tokens: api::tokens(&skill.name, &skill.about),
                seen,
                changed,
                blocked,
                error: match body.join(FILE).is_file() {
                    true => String::new(),
                    false => tr("原文件夹中已没有此技能").into(),
                },
                skill,
            });
        }
        let far: BTreeSet<String> = (skills.iter())
            .filter(|row| matches!(row.skill.from, From::Dir { .. }))
            .map(|row| row.skill.source.clone())
            .filter(|dir| !dir.is_empty() && !Path::new(&crate::dirs::real(dir)).is_dir())
            .collect();
        Shelf {
            far: far.into_iter().collect(),
            auto: (self.around.sources.auto().into_iter())
                .map(|(url, _)| url)
                .collect(),
            own: self.own(&readers, &paths, &placed_all),
            skills,
            programs: (known.into_iter())
                .map(|one| api::Program {
                    dir: (one.places.first().and_then(|dirs| dirs.first()))
                        .map(|dir| crate::dirs::shown(&dir.to_string_lossy()))
                        .unwrap_or_default(),
                    id: one.id,
                    name: one.name,
                    there: one.there,
                    error: one.error,
                })
                .collect(),
        }
    }

    /// 各家的目录里、不归 Kuai 管的。
    fn own(
        &self,
        readers: &[Reader],
        paths: &BTreeMap<String, PathBuf>,
        placed: &BTreeSet<String>,
    ) -> Vec<Own> {
        // 几处指着同一份的（几套配置用链接共用）合成一条，路径写真正在的那处
        let mut found: BTreeMap<String, Own> = BTreeMap::new();
        let locked = pull::locked();
        for (key, dir) in paths {
            let programs: BTreeSet<&str> = (readers.iter())
                .filter(|one| one.dirs.contains(key))
                .map(|one| one.id.as_str())
                .collect();
            let Ok(list) = std::fs::read_dir(dir) else {
                continue;
            };
            let aside = aside(dir);
            for one in list.flatten() {
                let path = one.path();
                let name = one.file_name().to_string_lossy().into_owned();
                let dead = is_link(&path) && std::fs::metadata(&path).is_err();
                let text = match std::fs::read_to_string(path.join(FILE)) {
                    Ok(text) => text,
                    Err(_) if dead => String::new(),
                    Err(_) => continue,
                };
                let spot = dir_key(&path);
                // 放好的，和 Kuai 管着、正文暂时没了的
                if placed.contains(&spot) || (dead && placed.contains(&dir_key(&dir.join(&name)))) {
                    continue;
                }
                let (_, about) = api::head(&text);
                let link = match is_link(&path) {
                    true if dead => links::aim(&path).unwrap_or_default(),
                    false if !aside => PathBuf::new(),
                    _ => std::fs::canonicalize(&path).unwrap_or_default(),
                };
                let mut made = Own {
                    dead,
                    inside: aside && !is_link(&path),
                    from: locked
                        .get(&name)
                        .map_or(String::new(), |one| one.source.clone()),
                    name,
                    about,
                    path: crate::dirs::shown(&path.to_string_lossy()),
                    programs: programs.iter().map(|id| id.to_string()).collect(),
                    link: crate::dirs::shown(&fr_core::dir::show(&link)),
                };
                // 名称不一样的是两个技能
                match found.entry(format!("{spot}|{}", made.name)) {
                    Entry::Vacant(empty) => drop(empty.insert(made)),
                    Entry::Occupied(mut old) => {
                        let old = old.get_mut();
                        if !old.link.is_empty() && made.link.is_empty() {
                            std::mem::swap(old, &mut made);
                        }
                        old.inside |= made.inside;
                        old.programs.append(&mut made.programs);
                        old.programs.sort();
                        old.programs.dedup();
                    }
                }
            }
        }
        let mut found: Vec<Own> = found.into_values().collect();
        found.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
        found
    }

    fn find(&self, name: &str) -> Result<Skill> {
        let mut kept = self.kept.locked();
        let found = kept.get().skills.iter().find(|one| one.name == name);
        found.cloned().ok_or_else(gone)
    }

    // ---------- 装 ----------

    /// 下载、读目录，看有哪些。
    fn fetch(&self, ask: &Fetch) -> Result<Fetched> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        if !ask.only.is_empty()
            && let Some(taken) = self.from_source(ask)?
        {
            return Ok(taken);
        }
        let source = api::source(&ask.source)
            .ok_or_else(|| refuse(ErrorCode::BadRequest, tr("无法识别此地址")))?;
        let (from, root, under) = match source {
            Source::Git { url, branch, path } => {
                let (url, login) = source::split_login(&url);
                let beside = self.root.join("skills-new");
                std::fs::create_dir_all(&beside)?;
                let staged = source::fetch_at(&url, &branch, &login, &beside).map_err(failed)?;
                let root = staged.dir().to_path_buf();
                let from = Staging::Git {
                    staged,
                    url,
                    branch,
                    under: None,
                };
                (from, root, path)
            }
            Source::Dir(path) => {
                let path = match path.strip_prefix('~') {
                    Some(rest) => PathBuf::from(fr_core::dir::home())
                        .join(rest.trim_start_matches(['/', '\\'])),
                    None => PathBuf::from(path),
                };
                if !path.is_dir() {
                    return Err(failed(tf!("目录不存在：{path}", path = path.display())));
                }
                (Staging::Dir, path, String::new())
            }
        };
        let start = match under.is_empty() {
            true => root.clone(),
            false => root.join(&under),
        };
        let mut places = Vec::new();
        gather(&start, 0, &mut places);
        let known = self.kept.locked().get().skills.clone();
        let mut found = BTreeMap::new();
        let mut list = Vec::new();
        for place in places {
            let one = self.seen_in(&place, &root, &known);
            if (ask.only.is_empty() || ask.only == one.name) && !found.contains_key(&one.name) {
                found.insert(one.name.clone(), place);
                list.push(one);
            }
        }
        if list.is_empty() {
            let why = match ask.only.is_empty() {
                true => tr("未找到技能").to_string(),
                false => tf!("未找到技能 {name}", name = ask.only),
            };
            return Err(failed(why));
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(self.stage(from, found, list))
    }

    /// 名单上的来源里的一个：不用整个仓库取一遍。
    fn from_source(&self, ask: &Fetch) -> Result<Option<Fetched>> {
        let beside = self.root.join("skills-new");
        std::fs::create_dir_all(&beside)?;
        let taken = (self.around.sources).take(&ask.source, &ask.only, &beside);
        let Some(taken) = taken else {
            return Ok(None);
        };
        let (staged, listed) = taken.map_err(|why| refuse(ErrorCode::Failed, why))?;
        let dir = staged.dir().to_path_buf();
        let known = self.kept.locked().get().skills.clone();
        let seen = Found {
            name: listed.name.clone(),
            path: listed.path.clone(),
            has: known.iter().any(|one| one.name == listed.name),
            ..self.seen_in(&dir, &dir, &known)
        };
        let from = match listed.artifact {
            Some(artifact) => Staging::Site {
                staged,
                url: ask.source.clone(),
                digest: artifact.digest,
            },
            None => Staging::Git {
                staged,
                url: ask.source.clone(),
                branch: String::new(),
                under: Some(listed.path),
            },
        };
        let found = BTreeMap::from([(listed.name, dir)]);
        Ok(Some(self.stage(from, found, vec![seen])))
    }

    /// 放在一边等着装。
    fn stage(&self, from: Staging, found: BTreeMap<String, PathBuf>, list: Vec<Found>) -> Fetched {
        let key = fr_core::askpass::random_token();
        let mut stages = self.stages.locked();
        stages.retain(|_, one| one.until > Instant::now());
        stages.insert(
            key.clone(),
            Stage {
                from,
                found,
                until: Instant::now() + STAGED,
            },
        );
        Fetched { key, list }
    }

    /// 下载来的一个：叫什么、多大、有没有要留意的。
    fn seen_in(&self, dir: &Path, root: &Path, known: &[Skill]) -> Found {
        let text = tree::read(dir, FILE, TEXT).unwrap_or_default();
        let (name, about) = api::head(&text);
        let folder = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let name = match api::is_name(&name) {
            true => name,
            false => folder,
        };
        let path = dir.strip_prefix(root).unwrap_or(Path::new(""));
        let mut made = Found {
            has: known.iter().any(|one| one.name == name),
            path: path.to_string_lossy().replace('\\', "/"),
            about,
            ..Found::default()
        };
        if !api::is_name(&name) {
            made.bad = tr("技能名称无效").into();
        }
        made.name = name;
        match tree::walk(dir, false) {
            Err(why) => made.bad = why,
            Ok(items) => {
                let mut files = Vec::new();
                for item in &items {
                    if item.kind != tree::Kind::File {
                        made.bad = tf!("包含链接：{path}", path = item.relative);
                        continue;
                    }
                    let size = std::fs::metadata(&item.path).map_or(0, |meta| meta.len());
                    files.push((item.relative.clone(), size));
                    if let Ok(text) = tree::read(dir, &item.relative, TEXT) {
                        made.findings.extend(api::scan(&item.relative, &text));
                    }
                }
                made.files = files.len();
                made.size = files.iter().map(|(_, size)| size).sum();
                if let Some(why) = api::unfit(&files) {
                    made.bad = why;
                }
            }
        }
        made
    }

    /// 装上看过的几个。
    fn add(&self, ask: &Add, asked: Option<fr_core::mcp::Asked>) -> Result<()> {
        let stage = self.stages.locked().remove(&ask.key);
        let stage =
            stage.ok_or_else(|| refuse(ErrorCode::NotFound, tr("下载的内容已清理，请重新添加")))?;
        let done = self.add_from(&stage, ask, asked);
        // 没装成的留着，改了再来不用重新下载
        if done.is_err() {
            self.stages.locked().insert(ask.key.clone(), stage);
        }
        done?;
        self.settle();
        Ok(())
    }

    fn add_from(&self, stage: &Stage, ask: &Add, asked: Option<fr_core::mcp::Asked>) -> Result<()> {
        let root = match &stage.from {
            Staging::Git { staged, .. } | Staging::Site { staged, .. } => {
                staged.dir().to_path_buf()
            }
            Staging::Dir => PathBuf::new(),
        };
        let known = self.kept.locked().get().skills.clone();
        let mut ready = Vec::new();
        for name in &ask.names {
            let dir = stage.found.get(name).ok_or_else(gone)?;
            // 再看一遍：本机目录的可能又变了
            let seen = self.seen_in(dir, &root, &known);
            let seen = Found {
                has: known.iter().any(|one| one.name == *name),
                ..seen
            };
            if !seen.bad.is_empty() {
                return Err(refuse(
                    ErrorCode::BadRequest,
                    format!("{name}: {}", seen.bad),
                ));
            }
            if seen.has {
                return Err(refuse(
                    ErrorCode::Conflict,
                    tf!("已有同名技能 {name}", name),
                ));
            }
            if !seen.findings.is_empty() && !ask.anyway {
                return Err(refuse(
                    ErrorCode::Conflict,
                    tf!("{name} 有需要留意的内容，请先查看", name),
                ));
            }
            let from = match &stage.from {
                Staging::Git {
                    staged,
                    url,
                    branch,
                    under,
                } => From::Git {
                    url: url.clone(),
                    path: under.clone().unwrap_or_else(|| seen.path.clone()),
                    branch: branch.clone(),
                    commit: staged.commit.clone(),
                },
                Staging::Site { url, digest, .. } => From::Site {
                    url: url.clone(),
                    digest: digest.clone(),
                },
                Staging::Dir if ask.stay => pull::stay(dir),
                Staging::Dir => From::Dir {
                    path: crate::dirs::shown(&dir.to_string_lossy()),
                },
            };
            ready.push((name, dir, from));
        }
        for (name, dir, from) in ready {
            self.keep(name, dir, from, asked.clone())?;
        }
        Ok(())
    }

    /// 拷进库里，记下来。
    fn keep(
        &self,
        name: &str,
        dir: &Path,
        from: From,
        asked: Option<fr_core::mcp::Asked>,
    ) -> Result<()> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let files = sums(dir).map_err(failed)?;
        let text = tree::read(dir, FILE, TEXT)?;
        let source = self.origin(&from, &self.around.sources.folders());
        let _one = self.settling.locked();
        if !matches!(from, From::Stay { .. }) {
            tree::remove(&self.home(name));
            self.store(name, dir, &files, renews(&from), (None, &[]))?;
        }
        self.kept.locked().change(|kept| {
            kept.skills.retain(|one| one.name != name);
            kept.skills.push(Skill {
                name: name.to_string(),
                about: api::head(&text).1,
                from,
                files,
                asked,
                source,
                ..Skill::default()
            });
        })
    }

    /// 从哪个来源来的（[`Skill::source`]）。文件夹里的是名单上包着它的那个，几个都包着的取最里面的；都没有的是它所在的目录。
    fn origin(&self, from: &From, folders: &[String]) -> String {
        let path = match from {
            From::Git { url, .. } | From::Site { url, .. } => return url.clone(),
            From::Dir { path } | From::Stay { path, .. } => path,
            _ => return String::new(),
        };
        let dir = fr_core::dir::show(Path::new(&crate::dirs::real(path)));
        let holds = |folder: &&String| fr_core::worktree::inside(&dir, &crate::dirs::real(folder));
        if let Some(folder) = folders.iter().filter(holds).max_by_key(|one| one.len()) {
            return folder.clone();
        }
        let above = Path::new(&dir).parent().unwrap_or(Path::new(&dir));
        crate::dirs::shown(&fr_core::dir::show(above))
    }

    /// 库里的正文换成 `dir` 里的。`base`：留一份原样。`was` 是以前装的那一份的散列：用户改过的文件留着，`take` 里的备份了再换。
    fn store(
        &self,
        name: &str,
        dir: &Path,
        files: &BTreeMap<String, String>,
        base: bool,
        (was, take): (Option<&BTreeMap<String, String>>, &[String]),
    ) -> Result<()> {
        let home = self.home(name);
        if base {
            self.place(dir, files, &self.base(name))?;
        }
        let Some(was) = was.filter(|_| home.is_dir()) else {
            return self.place(dir, files, &home);
        };
        match self.spread(name, dir, &home, files, (was, take)).1 {
            err if err.is_empty() => Ok(()),
            err => Err(refuse(ErrorCode::Failed, err)),
        }
    }

    /// `at` 换成 `dir` 里的 `files`：先放在旁边，再整个换上去。
    fn place(&self, dir: &Path, files: &BTreeMap<String, String>, at: &Path) -> Result<()> {
        let failed = |err: std::io::Error| {
            refuse(
                ErrorCode::Failed,
                tf!("无法写入 {path}：{err}", path = at.display(), err = err),
            )
        };
        let staged = source::Staged::new(&self.root.join("skills-new"));
        for file in files.keys() {
            put(dir, staged.dir(), file).map_err(failed)?;
        }
        std::fs::create_dir_all(at.parent().unwrap_or(&self.root)).map_err(failed)?;
        tree::remove(at);
        (staged.settle(at)).map_err(|why| refuse(ErrorCode::Failed, why))
    }

    // ---------- 更新 ----------

    /// 更新一个：用户改过的文件默认留着，`take` 里的换成新的。检查出新的问题先不动，回那几处。
    fn update(&self, ask: &Update) -> Result<Vec<api::Finding>> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let skill = self.find(&ask.name)?;
        let (staged, dir, from) = self.latest(&skill)?;
        let seen = self.seen_in(&dir, staged.dir(), &[]);
        if !seen.bad.is_empty() {
            return Err(failed(seen.bad));
        }
        // 装的时候已经放行过的不再问
        let fresh: Vec<api::Finding> = (seen.findings.into_iter())
            .filter(|one| {
                let old = tree::read(&self.body(&skill), &one.file, TEXT).unwrap_or_default();
                !old.lines()
                    .any(|line| line.trim().starts_with(one.text.as_str()))
            })
            .collect();
        if !fresh.is_empty() && !ask.anyway {
            return Ok(fresh);
        }
        let files = sums(&dir).map_err(failed)?;
        let text = tree::read(&dir, FILE, TEXT)?;
        {
            let _one = self.settling.locked();
            self.store(
                &skill.name,
                &dir,
                &files,
                true,
                (Some(&skill.files), &ask.take),
            )?;
            self.kept.locked().change(|kept| {
                if let Some(one) = kept.skills.iter_mut().find(|one| one.name == skill.name) {
                    one.about = api::head(&text).1;
                    (one.from, one.files) = (from, files);
                    one.newer.clear();
                }
            })?;
            let now = self.as_is(&self.find(&skill.name)?);
            for old in skill.placed.iter().filter(|one| !one.link) {
                self.lay(&now, Path::new(&old.dir), Some(old), &ask.take, false);
            }
        }
        self.settle();
        Ok(Vec::new())
    }

    // ---------- 看 ----------

    fn read(&self, name: &str, path: &str, file: &str) -> Result<Shown> {
        let dir = match path.is_empty() {
            true => {
                let skill = self.find(name)?;
                self.body(&skill)
            }
            // 只看列出来的那几个
            false => {
                let shelf = self.shelf();
                let known = shelf.own.iter().any(|one| one.path == path);
                match known {
                    true => PathBuf::from(crate::dirs::real(path)),
                    false => return Err(gone()),
                }
            }
        };
        let file = match file.is_empty() {
            true => FILE,
            false => file,
        };
        let dir = std::fs::canonicalize(&dir)?;
        self.shown(&dir, file)
    }

    /// 下载来、还没装的一个的文件。
    fn read_staged(&self, key: &str, name: &str, file: &str) -> Result<Shown> {
        let dir = (self.stages.locked().get(key)).and_then(|stage| stage.found.get(name).cloned());
        let dir = dir.ok_or_else(gone)?;
        let file = match file.is_empty() {
            true => FILE,
            false => file,
        };
        self.shown(&dir, file)
    }

    fn shown(&self, dir: &Path, file: &str) -> Result<Shown> {
        let files = tree::walk(dir, false).map_err(|why| refuse(ErrorCode::Failed, why))?;
        Ok(Shown {
            text: tree::read(dir, file, TEXT)
                .map_err(|_| refuse(ErrorCode::Failed, tr("此文件无法显示")))?,
            files: files.into_iter().map(|item| item.relative).collect(),
            findings: self.seen_in(dir, dir, &[]).findings,
        })
    }

    /// 用户在 `dir`（技能自己的目录，或者库里的正文）里改过的：原来的和现在的。
    fn diff(&self, name: &str, dir: &str) -> Result<Changes> {
        let skill = self.find(name)?;
        let key = dir_key(Path::new(&crate::dirs::real(dir)));
        let body = self.body(&skill);
        let (from, to, files) = match dir_key(&body) == key {
            true => {
                let files = self.edited(&skill);
                (self.base(name), body, files)
            }
            false => {
                let at = |one: &Placed| Path::new(&one.dir).join(name);
                let place = (skill.placed.iter()).find(|one| dir_key(&at(one)) == key);
                let place = place.ok_or_else(gone)?;
                let to = at(place);
                let files = (place.files.iter())
                    .filter(|(file, sum)| sum_at(&to, file).as_ref() != Some(*sum))
                    .map(|(file, _)| file.clone());
                let files = files.collect();
                (body, to, files)
            }
        };
        let list = (files.into_iter()).map(|file| Change {
            ours: tree::read(&from, &file, TEXT).ok(),
            theirs: tree::read(&to, &file, TEXT).ok(),
            file,
        });
        Ok(Changes {
            list: list.collect(),
        })
    }

    // ---------- 接口 ----------

    /// `skills.*`。`asked`：会话里的 AI 发来的，只能加，加了等人允许。
    pub fn request(
        &self,
        method: &str,
        params: Value,
        asked: Option<fr_core::mcp::Asked>,
    ) -> Result<Value> {
        fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
            serde_json::from_value(params)
                .map_err(|err| refuse(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)))
        }
        fn list(value: &Value) -> Vec<String> {
            let all = value.as_array().into_iter().flatten();
            all.filter_map(|one| Some(one.as_str()?.to_string()))
                .collect()
        }
        let text = |name: &str| params[name].as_str().unwrap_or_default().to_string();
        let person = || match asked {
            Some(_) => Err(refuse(ErrorCode::Denied, tr("需由用户在 Kuai 中操作"))),
            None => Ok(()),
        };
        match method {
            m::LIST => {}
            m::FETCH => return Ok(serde_json::to_value(self.fetch(&read(params)?)?)?),
            m::ADD => self.add(&read(params)?, asked)?,
            m::READ => {
                let shown = match text("key") {
                    key if key.is_empty() => self.read(&text("name"), &text("path"), &text("file")),
                    key => self.read_staged(&key, &text("name"), &text("file")),
                };
                return Ok(serde_json::to_value(shown?)?);
            }
            m::DIFF => {
                return Ok(serde_json::to_value(
                    self.diff(&text("name"), &text("dir"))?,
                )?);
            }
            m::CHECK => {
                self.check(&list(&params["names"]))?;
            }
            m::SWITCH => {
                person()?;
                let ask: Switch = read(params)?;
                self.find(&ask.name)?;
                if Program::by_id(&ask.program).is_none() {
                    return Err(refuse(
                        ErrorCode::BadRequest,
                        tf!("没有程序 {program}", program = ask.program),
                    ));
                }
                self.kept.locked().change(|kept| {
                    if let Some(one) = kept.skills.iter_mut().find(|one| one.name == ask.name) {
                        match ask.on {
                            true => one.off.remove(&ask.program),
                            false => one.off.insert(ask.program.clone()),
                        };
                    }
                })?;
                self.settle();
            }
            m::ALLOW => {
                person()?;
                let (name, digest) = (text("name"), text("digest"));
                self.renew_loose();
                let skill = self.find(&name)?;
                // 等着允许的时候正文被改过的：换回原样，请人再看一遍
                let edited = !self.edited(&skill).is_empty();
                if edited {
                    self.place(&self.base(&name), &skill.files, &self.home(&name))?;
                }
                if edited || skill.digest() != digest {
                    return Err(refuse(ErrorCode::Conflict, tr("内容已变化，请重新查看")));
                }
                self.kept.locked().change(|kept| {
                    if let Some(one) = kept.skills.iter_mut().find(|one| one.name == name) {
                        one.asked = None;
                    }
                })?;
                self.settle();
            }
            m::REMOVE => {
                person()?;
                let mut names = list(&params["names"]);
                if names.is_empty() {
                    names.push(text("name"));
                }
                for name in names {
                    self.remove(&name, params["keep"] == true)?;
                }
            }
            m::ADOPT => {
                person()?;
                self.adopt(&read(params)?)?;
            }
            m::DROP => {
                person()?;
                self.drop_own(&read::<api::Drop>(params)?.paths)?;
            }
            m::MEND => {
                person()?;
                self.mend(&read(params)?)?;
            }
            m::SEEN => {
                let names = list(&params["names"]);
                self.kept.locked().change(|kept| {
                    let all = kept.skills.iter_mut();
                    all.filter(|one| names.is_empty() || names.contains(&one.name))
                        .for_each(|one| one.fresh = false);
                })?;
            }
            m::UPDATE => {
                person()?;
                let findings = self.update(&read(params)?)?;
                if findings.is_empty() {
                    (self.around.changed)();
                }
                return Ok(json!({ "shelf": self.shelf(), "findings": findings }));
            }
            _ => {
                return Err(refuse(
                    ErrorCode::UnknownMethod,
                    tf!("未知方法：{method}", method),
                ));
            }
        }
        if method != m::LIST {
            (self.around.changed)();
        }
        Ok(serde_json::to_value(self.shelf())?)
    }

    /// `keep`：放出去的链接留着（只对留在原处的）。
    fn remove(&self, name: &str, keep: bool) -> Result<()> {
        let skill = self.find(name)?;
        if skill.from == From::Builtin {
            return Err(refuse(
                ErrorCode::BadRequest,
                tr("内置技能不能删除，可以停用"),
            ));
        }
        if let From::Plugin { plugin, .. } = &skill.from {
            return Err(refuse(
                ErrorCode::BadRequest,
                tf!(
                    "由插件「{name}」提供，请停用此技能或插件",
                    name = plugin.as_str()
                ),
            ));
        }
        let stays = matches!(skill.from, From::Stay { .. });
        let _one = self.settling.locked();
        // 先备份，没成的不删
        let home = self.home(name);
        let there = |file: &String| home.join(file).is_file();
        let edited: Vec<String> = self.edited(&skill).into_iter().filter(there).collect();
        let loose = matches!(skill.from, From::Dir { .. }) && home.is_dir();
        let saved = match edited.is_empty() {
            // 没有来源可以再装回来
            true => !loose || self.back_up_all(name, &home),
            false => self.back_up(name, &home, &edited),
        };
        if !saved {
            return Err(refuse(ErrorCode::Failed, tr("无法备份原有技能")));
        }
        for old in skill.placed.iter().filter(|_| !(keep && stays)) {
            self.withdraw(&skill, old);
        }
        self.kept
            .locked()
            .change(|kept| kept.skills.retain(|one| one.name != name))?;
        if !stays {
            tree::remove(&self.home(name));
            tree::remove(&self.base(name));
        }
        Ok(())
    }
}

/// `dir` 下面有 `SKILL.md` 的目录。技能里面不再找；`.git`、`node_modules` 不进去。
fn gather(dir: &Path, deep: usize, found: &mut Vec<PathBuf>) {
    if dir.join(FILE).is_file() {
        return found.push(dir.to_path_buf());
    }
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    if deep > 5 || found.len() > 300 {
        return;
    }
    let mut list: Vec<PathBuf> = (list.flatten())
        .filter(|one| one.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|one| one.path())
        .filter(|path| !is_link(path))
        .filter(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            !matches!(name.as_str(), ".git" | "node_modules" | "target")
        })
        .collect();
    list.sort();
    for one in list {
        gather(&one, deep + 1, found);
    }
}

/// kuai 技能的正文，照主机的语言。
pub fn builtin(lang: Lang) -> String {
    crate::skill::text(lang).to_string()
}

/// kuaid 另用一个主目录时（测试、开发版）技能放在那里面，不动用户在用的：放在 `own` 下和 `user` 下一样的位置。
fn apart(dir: PathBuf, own: &Path, user: &Path) -> PathBuf {
    if own == user {
        return dir;
    }
    if dir.starts_with(own) {
        return dir;
    }
    match dir.strip_prefix(user) {
        Ok(rest) => own.join(rest),
        Err(_) => {
            use std::path::Component;
            let named = dir.components().filter_map(|part| match part {
                Component::Normal(name) => Some(name),
                _ => None,
            });
            own.join("outside").join(named.collect::<PathBuf>())
        }
    }
}

/// 读技能的几家：照各个预设的命令看用的是哪套配置（几套的都算），没有预设的照程序的名字。
pub fn known(native: &crate::native::Native, presets: &[fr_core::preset::Preset]) -> Vec<Known> {
    use fr_core::program::Skills;
    let places = |program: Program, command: &str| -> Vec<PathBuf> {
        let seat = crate::about::Seat::of(&native.carry_ctx(program.id, command, ""));
        let home = PathBuf::from(fr_core::dir::home());
        (program.reads.iter())
            .map(|one| match one {
                Skills::Config(_) => seat.config.join("skills"),
                Skills::Home(path) => home.join(path),
            })
            .map(|dir| apart(dir, &crate::dirs::home_dir(), &home))
            .collect()
    };
    (Program::all().filter(|program| !program.reads.is_empty()))
        .map(|program| {
            let mut all: Vec<Vec<PathBuf>> = Vec::new();
            for preset in presets.iter().filter(|preset| preset.shown) {
                let command = preset.run();
                if Program::of_command(&command) == Some(program) {
                    let made = places(program, &command);
                    if !all.contains(&made) {
                        all.push(made);
                    }
                }
            }
            if all.is_empty() {
                all.push(places(program, program.id));
            }
            Known {
                id: program.id.to_string(),
                name: program.label().to_string(),
                there: native.has_program(program, presets),
                places: all,
                error: String::new(),
                copies: !native.skill_links(program, presets),
            }
        })
        .collect()
}

/// 程序 `program` 的各套配置目录：各个预设的命令用的，加上没有预设时的那一套。
pub fn configs(
    native: &crate::native::Native,
    presets: &[fr_core::preset::Preset],
    program: &str,
) -> Vec<PathBuf> {
    let place = |command: &str| {
        crate::about::Seat::of(&native.carry_ctx(program, command, "")).config_dir()
    };
    let mut all = vec![place(program)];
    for command in presets.iter().map(|preset| preset.run()) {
        if Program::of_command(&command).is_some_and(|one| one.id == program) {
            let made = place(&command);
            if !all.contains(&made) {
                all.push(made);
            }
        }
    }
    all
}
