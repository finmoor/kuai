//! 技能库（规则在 [`fr_core::skills`]）：正文在 `~/.kuai/skills/<名称>/`，记录在 `~/.kuai/skill-lib.json`，照开关放进
//! 各家读的目录。
//!
//! 每次改了都整个对齐一遍（[`Lib::settle`]），说几次结果都一样；常驻进程启动时也对一次。每个文件单独看：
//! 磁盘上的和放的时候一样，才换、才删；不一样是用户改过的，留着。放的是文件不是链接：Antigravity 不认目录联接。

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
    self as api, Add, Change, Changes, FILE, Fetch, Fetched, Found, From, Own, Placed, Reader, Row,
    Seen, Shelf, Shown, Skill, Source, Switch, Update, method as m,
};
use fr_core::tf;
use fr_plugin::curl::{self, Ask};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::native::{source, tree};
use crate::private::Stored;
use crate::sync::LockExt as _;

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
}

#[derive(Debug, Clone, Default)]
pub struct Known {
    pub id: String,
    pub name: String,
    pub there: bool,
    pub places: Vec<Vec<PathBuf>>,
    pub error: String,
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
    },
    Dir,
}

pub struct Lib {
    root: PathBuf,
    kept: Mutex<Stored<Kept>>,
    stages: Mutex<BTreeMap<String, Stage>>,
    /// 别的主机加的，正在取正文
    taking: Mutex<BTreeMap<String, sync::Taking>>,
    /// 放、收一个一个来
    settling: Mutex<()>,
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

/// 一个文件现在的散列；没有、不是普通文件的是 None。
fn sum_at(dir: &Path, file: &str) -> Option<String> {
    let bytes = tree::bytes(dir, file, api::FILE_MOST).ok()?;
    Some(sum(&bytes))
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

/// 一处放成什么样了。
#[derive(Debug, Default, PartialEq, Eq)]
struct Laid {
    /// 用户改过
    changed: bool,
    /// 有别人放的同名技能
    blocked: bool,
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
            settling: Mutex::default(),
            root,
            around,
        })
    }

    fn home(&self, name: &str) -> PathBuf {
        self.root.join("skills").join(name)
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
                    paths.entry(key.clone()).or_insert_with(|| dir.clone());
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
        let same = sums(&home).is_ok_and(|now| now == files);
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
                    self.store(&seen.name, &dir, &files)?;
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
                self.withdraw(&skill.name, old);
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
        }
    }

    /// 照清单、开关把各处对齐。
    pub fn settle(&self) {
        let _one = self.settling.locked();
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        self.renew_builtin(&readers, &paths);
        self.renew_offers();
        let kept = self.kept.locked().get().clone();
        let mut done: BTreeMap<String, Vec<Placed>> = BTreeMap::new();
        for skill in &kept.skills {
            let on = |id: &str| skill.asked.is_none() && !skill.off.contains(id);
            let wanted: Vec<PathBuf> = (api::plan(&readers, &on).iter())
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
                    self.withdraw(&skill.name, old);
                }
            }
            for dir in wanted {
                let key = dir_key(&dir);
                let old = skill
                    .placed
                    .iter()
                    .find(|one| dir_key(Path::new(&one.dir)) == key);
                let (laid, now) = self.lay(skill, &dir, old, &[]);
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

    /// 有该放、还没放的（后来才装上的程序）就放。
    fn keep_up(&self) {
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        let kept = self.kept.locked().get().clone();
        let missing = kept.skills.iter().any(|skill| {
            let on = |id: &str| skill.asked.is_none() && !skill.off.contains(id);
            let placed =
                |key: &str| (skill.placed.iter()).any(|one| dir_key(Path::new(&one.dir)) == key);
            (api::plan(&readers, &on).iter())
                .filter(|key| !placed(key))
                .filter_map(|key| paths.get(key))
                .any(|dir| dir.join(&skill.name).symlink_metadata().is_err())
        });
        if missing {
            self.settle();
        }
    }

    /// 把一个技能放进技能目录 `dir`。`old` 是上次放的；`take`：用户改过、答应换成库里的文件。
    fn lay(
        &self,
        skill: &Skill,
        dir: &Path,
        old: Option<&Placed>,
        take: &[String],
    ) -> (Laid, Option<Placed>) {
        let (home, target) = (self.home(&skill.name), dir.join(&skill.name));
        let blocked = Laid {
            blocked: true,
            ..Laid::default()
        };
        if is_link(&target) {
            return (blocked, None);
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
            if ours {
                let _ = std::fs::remove_file(target.join(fr_core::skill::MARKER));
                (self.around.took)(dir);
            }
            if !same && !empty {
                self.back_up(&skill.name, &target, &[FILE.to_string()]);
                let _ = std::fs::remove_file(target.join(FILE));
            }
        }
        // 整个被用户删了的不装回去？开关还开着，就是要：照放
        let before = old
            .filter(|_| there)
            .map(|old| old.files.clone())
            .unwrap_or_default();
        let mut laid = Laid::default();
        let mut wrong = |err: std::io::Error| {
            if laid.error.is_empty() {
                laid.error = tf!("无法写入 {path}：{err}", path = target.display(), err = err);
            }
        };
        let mut changed = false;
        for (file, sum) in &skill.files {
            let now = sum_at(&target, file);
            if now.as_ref() == Some(sum) {
                continue;
            }
            // 没有的：以前也没放过的才放，放过又没了的是用户删的
            let ours = match &now {
                Some(now) => before.get(file) == Some(now),
                None => {
                    !before.contains_key(file)
                        && std::fs::symlink_metadata(target.join(file)).is_err()
                }
            };
            let taken = take.contains(file);
            if !ours && !taken {
                changed = true;
                continue;
            }
            if !ours && now.is_some() {
                self.back_up(&skill.name, &target, std::slice::from_ref(file));
            }
            if let Err(err) = put(&home, &target, file) {
                wrong(err);
            }
        }
        for (file, sum) in &before {
            if !skill.files.contains_key(file) && sum_at(&target, file).as_ref() == Some(sum) {
                let _ = std::fs::remove_file(target.join(file));
            }
        }
        laid.changed = changed;
        let placed = Placed {
            dir: fr_core::dir::show(dir),
            files: skill.files.clone(),
        };
        (laid, Some(placed))
    }

    /// 以前装的 kuai 技能，这一处不用再放了：没动过的删掉，不然那一家会看到两份。
    fn take_over(&self, dir: &Path) {
        let target = dir.join(api::BUILTIN);
        if look(dir, |_| String::new()).1.is_none() || is_link(&target) {
            return;
        }
        self.back_up(api::BUILTIN, &target, &[FILE.to_string()]);
        for file in [FILE, fr_core::skill::MARKER] {
            let _ = std::fs::remove_file(target.join(file));
        }
        prune(&target);
        (self.around.took)(dir);
    }

    /// 收回放出去的一处：用户改过、加进去的先备份。
    fn withdraw(&self, name: &str, old: &Placed) {
        let target = Path::new(&old.dir).join(name);
        if is_link(&target) || !target.is_dir() {
            return;
        }
        let items = tree::walk(&target, false).unwrap_or_default();
        let own: Vec<String> = (items.iter())
            .filter(|item| {
                old.files.get(&item.relative) != sum_at(&target, &item.relative).as_ref()
            })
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

    pub fn shelf(&self) -> Shelf {
        self.keep_up();
        let known = (self.around.programs)();
        let (readers, paths) = self.readers(&known);
        let kept = self.kept.locked().get().clone();
        let mut placed_all: BTreeSet<String> = BTreeSet::new();
        let mut skills = Vec::new();
        for skill in kept.skills {
            let at = |dir: &str| Path::new(dir).join(&skill.name);
            let spots: BTreeSet<String> = (skill.placed.iter())
                .map(|one| dir_key(&at(&one.dir)))
                .collect();
            // 放了的几处；那里是个链接、指到放了的一处的（几套配置共用一份），也算放了
            let keys: Vec<String> = (skill.placed.iter())
                .map(|one| dir_key(Path::new(&one.dir)))
                .chain((paths.iter()).filter_map(|(key, dir)| {
                    let target = dir.join(&skill.name);
                    (is_link(&target) && spots.contains(&dir_key(&target))).then(|| key.clone())
                }))
                .collect();
            placed_all.extend(spots);
            let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
            for reader in &readers {
                let on = skill.asked.is_none() && !skill.off.contains(&reader.id);
                let now = api::seen(&readers, reader, on, &keys);
                // 几套配置里有一套没放成的，写没放成的
                let worse = matches!(now, Seen::Blocked) || !seen.contains_key(&reader.id);
                if worse {
                    seen.insert(reader.id.clone(), now);
                }
            }
            let changed = (skill.placed.iter())
                .filter(|one| {
                    let target = at(&one.dir);
                    (skill.files.iter())
                        .any(|(file, sum)| sum_at(&target, file).as_ref() != Some(sum))
                })
                .map(|one| crate::dirs::shown(&at(&one.dir).to_string_lossy()))
                .collect();
            let on = |id: &str| skill.asked.is_none() && !skill.off.contains(id);
            let blocked = (api::plan(&readers, &on).iter())
                .filter(|key| !keys.contains(key))
                .filter_map(|key| paths.get(key))
                .map(|dir| crate::dirs::shown(&dir.join(&skill.name).to_string_lossy()))
                .collect();
            skills.push(Row {
                digest: skill.digest(),
                tokens: api::tokens(&skill.name, &skill.about),
                seen,
                changed,
                blocked,
                error: String::new(),
                skill,
            });
        }
        Shelf {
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
        for (key, dir) in paths {
            let programs: BTreeSet<&str> = (readers.iter())
                .filter(|one| one.dirs.contains(key))
                .map(|one| one.id.as_str())
                .collect();
            let Ok(list) = std::fs::read_dir(dir) else {
                continue;
            };
            for one in list.flatten() {
                let path = one.path();
                let Ok(text) = std::fs::read_to_string(path.join(FILE)) else {
                    continue;
                };
                let spot = dir_key(&path);
                if placed.contains(&spot) {
                    continue;
                }
                let name = one.file_name().to_string_lossy().into_owned();
                let (_, about) = api::head(&text);
                let link = match is_link(&path) {
                    true => std::fs::canonicalize(&path).unwrap_or_default(),
                    false => PathBuf::new(),
                };
                let mut made = Own {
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
        Ok(Fetched { key, list })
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
            Staging::Git { staged, .. } => staged.dir().to_path_buf(),
            Staging::Dir => PathBuf::new(),
        };
        let known = self.kept.locked().get().skills.clone();
        let mut ready = Vec::new();
        for name in &ask.names {
            let dir = stage.found.get(name).ok_or_else(gone)?;
            // 再看一遍：本机目录的可能又变了
            let seen = self.seen_in(dir, &root, &known);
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
                } => From::Git {
                    url: url.clone(),
                    path: seen.path.clone(),
                    branch: branch.clone(),
                    commit: staged.commit.clone(),
                },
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
        let _one = self.settling.locked();
        self.store(name, dir, &files)?;
        self.kept.locked().change(|kept| {
            kept.skills.retain(|one| one.name != name);
            kept.skills.push(Skill {
                name: name.to_string(),
                about: api::head(&text).1,
                from,
                files,
                asked,
                ..Skill::default()
            });
        })
    }

    /// 库里的正文换成 `dir` 里的：先放在旁边，再整个换上去。
    fn store(&self, name: &str, dir: &Path, files: &BTreeMap<String, String>) -> Result<()> {
        let failed = |err: std::io::Error| {
            let path = self.home(name);
            refuse(
                ErrorCode::Failed,
                tf!("无法写入 {path}：{err}", path = path.display(), err = err),
            )
        };
        let staged = source::Staged::new(&self.root.join("skills-new"));
        for file in files.keys() {
            put(dir, staged.dir(), file).map_err(failed)?;
        }
        let home = self.home(name);
        std::fs::create_dir_all(home.parent().unwrap_or(&self.root)).map_err(failed)?;
        tree::remove(&home);
        staged
            .settle(&home)
            .map_err(|why| refuse(ErrorCode::Failed, why))
    }

    // ---------- 更新 ----------

    /// 问各个来源有没有新的；问不到的照旧。
    fn check(&self, names: &[String]) -> Result<()> {
        let mut asked: BTreeMap<(String, String), Result<String, String>> = BTreeMap::new();
        let skills = self.kept.locked().get().skills.clone();
        let mut newer = BTreeMap::new();
        for skill in &skills {
            let From::Git {
                url,
                branch,
                commit,
                ..
            } = &skill.from
            else {
                continue;
            };
            if !names.is_empty() && !names.contains(&skill.name) {
                continue;
            }
            let head = asked
                .entry((url.clone(), branch.clone()))
                .or_insert_with(|| source::branch_head(url, branch, "", &self.root));
            if let Ok(head) = head {
                newer.insert(
                    skill.name.clone(),
                    if head == commit {
                        String::new()
                    } else {
                        head.clone()
                    },
                );
            }
        }
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                if let Some(head) = newer.remove(&skill.name) {
                    skill.newer = head;
                }
            }
        });
        // 一个来源也没问到：说清为什么
        match asked.values().find_map(|one| one.as_ref().err()) {
            Some(why) if asked.values().all(Result::is_err) => {
                Err(refuse(ErrorCode::Failed, why.clone()))
            }
            _ => Ok(()),
        }
    }

    /// 更新一个：用户改过的文件默认留着，`take` 里的换成新的。检查出新的问题先不动，回那几处。
    fn update(&self, ask: &Update) -> Result<Vec<api::Finding>> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let skill = self.find(&ask.name)?;
        let From::Git {
            url, path, branch, ..
        } = &skill.from
        else {
            return Err(refuse(ErrorCode::BadRequest, tr("此技能没有更新来源")));
        };
        let beside = self.root.join("skills-new");
        std::fs::create_dir_all(&beside)?;
        let staged = source::fetch_at(url, branch, "", &beside).map_err(failed)?;
        let dir = staged.dir().join(path);
        if !dir.join(FILE).is_file() {
            return Err(failed(tr("来源中已没有此技能").into()));
        }
        let seen = self.seen_in(&dir, staged.dir(), &[]);
        if !seen.bad.is_empty() {
            return Err(failed(seen.bad));
        }
        // 装的时候已经放行过的不再问
        let fresh: Vec<api::Finding> = (seen.findings.into_iter())
            .filter(|one| {
                let old = tree::read(&self.home(&skill.name), &one.file, TEXT).unwrap_or_default();
                !old.lines()
                    .any(|line| line.trim().starts_with(one.text.as_str()))
            })
            .collect();
        if !fresh.is_empty() && !ask.anyway {
            return Ok(fresh);
        }
        let files = sums(&dir).map_err(failed)?;
        let text = tree::read(&dir, FILE, TEXT)?;
        let from = From::Git {
            url: url.clone(),
            path: path.clone(),
            branch: branch.clone(),
            commit: staged.commit.clone(),
        };
        {
            let _one = self.settling.locked();
            self.store(&skill.name, &dir, &files)?;
            self.kept.locked().change(|kept| {
                if let Some(one) = kept.skills.iter_mut().find(|one| one.name == skill.name) {
                    one.about = api::head(&text).1;
                    (one.from, one.files) = (from, files);
                    one.newer.clear();
                }
            })?;
            let now = self.find(&skill.name)?;
            for old in &skill.placed {
                self.lay(&now, Path::new(&old.dir), Some(old), &ask.take);
            }
        }
        self.settle();
        Ok(Vec::new())
    }

    // ---------- 看 ----------

    fn read(&self, name: &str, path: &str, file: &str) -> Result<Shown> {
        let dir = match path.is_empty() {
            true => {
                self.find(name)?;
                self.home(name)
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

    /// 用户在 `dir`（技能自己的目录）里改过的：库里的和那里的。
    fn diff(&self, name: &str, dir: &str) -> Result<Changes> {
        let skill = self.find(name)?;
        let key = dir_key(Path::new(&crate::dirs::real(dir)));
        let at = |one: &Placed| Path::new(&one.dir).join(name);
        let place = (skill.placed.iter())
            .find(|one| dir_key(&at(one)) == key)
            .ok_or_else(gone)?;
        let (home, target) = (self.home(name), at(place));
        let list = (skill.files.iter())
            .filter(|(file, sum)| sum_at(&target, file).as_ref() != Some(*sum))
            .map(|(file, _)| Change {
                ours: tree::read(&home, file, TEXT).ok(),
                theirs: tree::read(&target, file, TEXT).ok(),
                file: file.clone(),
            })
            .collect();
        Ok(Changes { list })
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
            m::MARKET => {
                let list = market(&text("query")).map_err(|why| refuse(ErrorCode::Failed, why))?;
                return Ok(serde_json::to_value(api::Market { list })?);
            }
            m::CHECK => {
                let names = params["names"].as_array().into_iter().flatten();
                let names: Vec<String> = names
                    .filter_map(|one| Some(one.as_str()?.to_string()))
                    .collect();
                self.check(&names)?;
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
                if self.find(&name)?.digest() != digest {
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
                self.remove(&text("name"))?;
            }
            m::ADOPT => {
                person()?;
                self.adopt(&text("path"))?;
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

    fn remove(&self, name: &str) -> Result<()> {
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
        let _one = self.settling.locked();
        for old in &skill.placed {
            self.withdraw(name, old);
        }
        self.kept
            .locked()
            .change(|kept| kept.skills.retain(|one| one.name != name))?;
        tree::remove(&self.home(name));
        Ok(())
    }

    /// 把各家目录里已有的收进来：正文拷进库，原来的位置由 Kuai 接着管。
    fn adopt(&self, path: &str) -> Result<()> {
        let shelf = self.shelf();
        let own = shelf
            .own
            .iter()
            .find(|one| one.path == path)
            .ok_or_else(gone)?;
        if !own.link.is_empty() {
            return Err(refuse(
                ErrorCode::BadRequest,
                tr("此技能是链接，请在它指向的位置维护"),
            ));
        }
        let dir = PathBuf::from(crate::dirs::real(path));
        let seen = self.seen_in(&dir, &dir, &self.kept.locked().get().skills.clone());
        // 目录名和里面写的名称不一样的，照目录名：各家认的是目录
        if own.name != seen.name || !seen.bad.is_empty() {
            let why = match seen.bad.is_empty() {
                true => tr("技能名称与目录名不一致").to_string(),
                false => seen.bad,
            };
            return Err(refuse(ErrorCode::BadRequest, why));
        }
        if seen.has {
            return Err(refuse(
                ErrorCode::Conflict,
                tf!("已有同名技能 {name}", name = own.name),
            ));
        }
        let files: Vec<String> = sums(&dir)
            .map_err(|why| refuse(ErrorCode::Failed, why))?
            .into_keys()
            .collect();
        if !self.back_up(&own.name, &dir, &files) {
            return Err(refuse(ErrorCode::Failed, tr("无法备份原有技能")));
        }
        let from = From::Dir {
            path: path.to_string(),
        };
        self.keep(&own.name, &dir, from, None)?;
        // 只给原来就读得到的几家
        let had: BTreeSet<String> = own.programs.iter().cloned().collect();
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.skills.iter_mut().find(|one| one.name == own.name) {
                one.off = (shelf.programs.iter())
                    .map(|program| program.id.clone())
                    .filter(|id| !had.contains(id))
                    .collect();
            }
        })?;
        self.settle();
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

/// 在 skills.sh 里搜：只发搜的那几个字，不报安装。
fn market(query: &str) -> Result<Vec<api::Listed>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let ask = Ask {
        url: &api::search(query),
        host: "skills.sh",
        headers: &[("Accept", "application/json")],
        body: None,
        limit: Duration::from_secs(20),
        most: 2 << 20,
    };
    let got = curl::send(&ask).map_err(|err| err.said())?;
    match got.status {
        200 => api::listed(&got.body).ok_or_else(|| tr("内容无法识别").to_string()),
        status => Err(format!("HTTP {status}")),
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
