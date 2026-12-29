//! 一个插件源的配图。有人看才去取，存在 `<源>/shots/<编号>`；内容换了一份，还列着的接着用。
//!
//! 插件库画成卡片时一下要几十张：头一个去取，等它的这一阵里来的凑成一批，一次取齐。

use std::collections::{BTreeSet, HashMap};

use fr_core::library::{Picture, SHOT_BYTES, ShotInfo};

use super::*;

/// 取一批最多等多久
const BRING: Duration = Duration::from_secs(120);
/// 没取成的，过这么久再试
const REST: Duration = Duration::from_secs(30);
/// 一批最多几张
const BATCH: usize = 32;
/// 一个源的图最多存这么多（字节），满了重新来
const KEEP: u64 = 256 * 1024 * 1024;
/// 取的时候，仓库里除了图还会多出来的（字节）
const SLACK: u64 = 1024 * 1024;

pub struct Album {
    dir: PathBuf,
    state: Mutex<State>,
    /// 一次只取一批
    bringing: Mutex<()>,
}

#[derive(Default)]
struct State {
    /// 等着取的
    wanted: BTreeSet<String>,
    /// 取来了，用不了的：编号 → 原因。同一个编号内容不会变，不再取
    bad: HashMap<String, String>,
    /// 上次没取成：什么时候、为什么
    failed: Option<(Instant, String)>,
}

fn missing() -> String {
    tr("未找到该图片").to_string()
}

impl Shelf {
    fn pictures(&self) -> impl Iterator<Item = &Picture> {
        let spare = self.note.spare.iter().map(|one| &one.shots);
        (self.note.plugins.iter().map(|item| &item.shots))
            .chain(spare)
            .flatten()
            .flat_map(|shot| shot.pictures())
    }

    fn lists(&self, id: &str) -> bool {
        self.pictures().any(|one| one.id == id)
    }

    /// `bytes` 当 `id` 这张图合不合用。同一份内容可能用两种扩展名列着，有一种对得上就行。
    fn fits(&self, id: &str, bytes: &[u8]) -> Result<ShotInfo, String> {
        let listed = self.pictures().filter(|one| one.id == id);
        let mut fit = Err(missing());
        for one in listed {
            fit = ShotInfo::check(bytes, &one.mime);
            if fit.is_ok() {
                break;
            }
        }
        fit
    }
}

impl Repo<'_> {
    /// 取这几个文件，写进 `into`，名字就是编号。加起来超过 `most` 字节的停下，回 false。
    fn files(&self, ids: &[&str], into: &Path, most: u64) -> Result<bool, String> {
        let entries: String = (ids.iter())
            .map(|id| format!("100644 blob {id}\t{id}\0"))
            .collect();
        let tree = self.with(
            READ,
            &["mktree", "-z", "--missing"],
            Some(entries.into_bytes()),
        )?;
        // 先整批取进仓库，才写出来：两处都看着
        let objects = self.dir.join("objects");
        let room = tree::size(&objects).unwrap_or(0) + most + SLACK;
        let big = || tree::over(into, most) || tree::over(&objects, room);
        self.lay(BRING, &line(tree), into, &big)
    }
}

impl Album {
    pub fn new(source: &Path) -> Album {
        Album {
            dir: source.join(library::SHOTS),
            state: Mutex::default(),
            bringing: Mutex::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 内容换成了 `shelf`：不列了的删掉，没取成的可以再试。
    pub fn follow(&self, shelf: Option<&Shelf>) {
        let mut state = self.state.locked();
        state.bad.clear();
        state.failed = None;
        drop(state);
        // 正取着的：下次再收拾
        let _bringing = match self.bringing.try_lock() {
            Err(TryLockError::WouldBlock) => return,
            held => held,
        };
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let listed = shelf.is_some_and(|shelf| shelf.lists(&name.to_string_lossy()));
            if !listed {
                discard(&entry.path());
            }
        }
    }

    /// `shelf` 列着的一张，没有的去取。
    pub fn get(&self, shelf: &Shelf, id: &str) -> Result<(ShotInfo, Vec<u8>), String> {
        if !shelf.lists(id) {
            return Err(missing());
        }
        let since = Instant::now();
        let kept = || {
            let bytes = std::fs::read(self.dir.join(id)).ok()?;
            Some((shelf.fits(id, &bytes).ok()?, bytes))
        };
        if let Some(kept) = kept() {
            return Ok(kept);
        }
        self.state.locked().wanted.insert(id.to_string());
        let _bringing = self.bringing.locked();
        // 等的时候别人一起取来了
        if let Some(kept) = kept() {
            return Ok(kept);
        }
        let ids = {
            let mut state = self.state.locked();
            if let Some(why) = state.bad.get(id) {
                return Err(why.clone());
            }
            if let Some((at, why)) = &state.failed
                && (*at >= since || at.elapsed() < REST)
            {
                return Err(why.clone());
            }
            let mut all = std::mem::take(&mut state.wanted);
            all.remove(id);
            all.retain(|one| shelf.lists(one) && !state.bad.contains_key(one));
            let mut all = all.into_iter();
            let ids: Vec<String> = [id.to_string()]
                .into_iter()
                .chain(all.by_ref().take(BATCH - 1))
                .collect();
            state.wanted.extend(all);
            ids
        };
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let done = self.bring(shelf, &ids);
        self.state.locked().failed = done.clone().err().map(|why| (Instant::now(), why));
        done?;
        let bad = || self.state.locked().bad.get(id).cloned();
        kept().ok_or_else(|| bad().unwrap_or_else(missing))
    }

    /// 取这几张，存下来；用不了的记进 [`State::bad`]。没取成的报错。
    fn bring(&self, shelf: &Shelf, ids: &[&str]) -> Result<(), String> {
        let staged = Staged::new(&self.dir);
        let most = SHOT_BYTES * ids.len() as u64;
        if !shelf.with(|repo| repo.files(ids, staged.dir(), most))? {
            // 里面有很大的，不知道是哪张：一张一张来
            if let [id] = ids {
                self.reject(shelf, id, ShotInfo::too_big());
                return Ok(());
            }
            return ids.iter().try_for_each(|id| self.bring(shelf, &[id]));
        }
        if tree::over(&self.dir, KEEP) {
            for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
                if entry.path() != staged.dir() {
                    discard(&entry.path());
                }
            }
        }
        for id in ids {
            let from = staged.dir().join(id);
            let bytes = std::fs::read(&from).map_err(io)?;
            match shelf.fits(id, &bytes) {
                Ok(_) => std::fs::rename(&from, self.dir.join(id)).map_err(io)?,
                Err(why) => self.reject(shelf, id, why),
            }
        }
        Ok(())
    }

    fn reject(&self, shelf: &Shelf, id: &str, why: String) {
        crate::daemon::log(&format!(
            "Skipping picture {id} in plugin source {}: {why}",
            shelf.note.url
        ));
        self.state.locked().bad.insert(id.to_string(), why);
    }
}

#[cfg(test)]
impl Album {
    /// 占着，不让取。
    pub fn hold(&self) -> std::sync::MutexGuard<'_, ()> {
        self.bringing.locked()
    }

    /// 几张等着取。
    pub fn waiting(&self) -> usize {
        self.state.locked().wanted.len()
    }
}

fn discard(path: &Path) {
    match path.is_dir() {
        true => tree::remove(path),
        false => drop(std::fs::remove_file(path)),
    }
}
