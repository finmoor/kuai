//! 压缩包当目录看：`fs.*` 说的地方走进了一个压缩包（`repo` 就是它，或 `path` 穿过它），由清单里写了
//! `[[files]]` 的插件读。只读。
//!
//! 一个压缩包打开一次（`files.open`，kuaid 起的 `key`），各个客户端共用，闲了 [`IDLE`] 就关；插件重起过的
//! 照原来的 `key` 再打开一次。读里面的一个文件先请插件整份取到这里的临时目录，再照普通文件一段段读。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::files;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode, FsEntry, FsStat, sftp_listable};
use fr_core::tf;
use fr_plugin::proto::{
    FileEntry, FilesAt, FilesClose, FilesGet, FilesListed, FilesOpen, FilesOpened,
};
use fr_plugin::rpc::RpcError;

use super::plugins::{Plugins, Running};

/// 没人看了这么久就关掉
const IDLE: Duration = Duration::from_secs(180);
/// 取出来的文件没人读了这么久就删
const KEEP: Duration = Duration::from_secs(60);
/// 取出来以后盘上至少还剩这么多
const SPARE: u64 = 64 << 20;

/// 压缩包里的一处。
pub struct Inside {
    /// 压缩包在主机上的完整路径
    source: PathBuf,
    /// 里面的路径，`/` 隔开、开头没有；它的根是空的
    path: String,
    plugin: String,
    /// 清单里 `[[files]]` 的编号
    files: String,
}

#[derive(Default)]
pub struct Archives {
    open: Mutex<HashMap<PathBuf, Slot>>,
    /// 取出来的放在哪
    dir: Mutex<Option<PathBuf>>,
}

/// 一个压缩包打开着的那一份；打开、重新打开时锁着，别的压缩包不用等。
type Slot = Arc<Mutex<Option<Arc<Opened>>>>;

struct Opened {
    plugin: String,
    running: Arc<Running>,
    key: String,
    /// 打开时压缩包的修改时间、大小：变了就重新打开
    stamp: (u64, u64),
    root: String,
    used: Mutex<Instant>,
    taken: Mutex<HashMap<String, Arc<Mutex<Option<Taken>>>>>,
}

impl Inside {
    /// 压缩包所在的盘还剩多少。
    pub fn space(&self) -> Result<fr_core::protocol::FsSpace> {
        files::space(&split(&self.source).0)
    }
}

/// 要改压缩包里的。
pub fn read_only() -> anyhow::Error {
    ApiError::new(ErrorCode::Unsupported, tr("压缩包为只读")).into()
}

/// 取出来的一个文件；丢掉就删。
struct Taken {
    file: PathBuf,
    stat: FsStat,
    used: Instant,
}

impl Drop for Taken {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // 插件退出了的发不出去，不要紧
        let key = self.key.clone();
        self.running.notify("files.close", FilesClose { key });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Archives {
    /// 取出来的放在 `root`（`~/.kuai`）下；上次留下的删掉。
    pub fn load(&self, root: &Path) {
        let dir = root.join("run").join("archives");
        let _ = std::fs::remove_dir_all(&dir);
        *lock(&self.dir) = Some(dir);
    }

    /// `repo` 下的 `path` 在不在一个压缩包里；不在的是 None。压缩包自己当文件看，`whole` 时（列目录）
    /// 当目录看。`confine`：压缩包只认仓库里的，见 [`files::confined`]。
    pub fn find(
        &self,
        plugins: &Plugins,
        (repo, path): (&str, &str),
        whole: bool,
        confine: bool,
    ) -> Result<Option<Inside>> {
        let known = plugins.archives();
        if known.is_empty() {
            return Ok(None);
        }
        let inside = |source: PathBuf, path: &str, by: (String, String)| Inside {
            source,
            path: path.to_string(),
            plugin: by.0,
            files: by.1,
        };
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let name = repo.rsplit(['/', '\\']).next().unwrap_or_default();
        if let Some(by) = opener(&known, name)
            && Path::new(repo).is_file()
        {
            return Ok(Some(inside(repo.into(), &normal(&parts, path)?, by)));
        }
        for (at, part) in parts.iter().enumerate() {
            let last = at + 1 == parts.len();
            let Some(by) = opener(&known, part).filter(|_| whole || !last) else {
                continue;
            };
            let upto = parts[..=at].join("/");
            // 名字不对的由普通的那条路报
            let Ok(full) = files::resolve(repo, &upto) else {
                return Ok(None);
            };
            if !full.is_file() {
                continue;
            }
            let full = match confine {
                true => files::confined(repo, &upto)?.unwrap_or(full),
                false => full,
            };
            return Ok(Some(inside(full, &normal(&parts[at + 1..], path)?, by)));
        }
        Ok(None)
    }

    /// 列出一层。`.git` 照普通目录的规矩，`all` 才列。
    pub fn list(&self, plugins: &Plugins, at: &Inside, all: bool) -> Result<Vec<FsEntry>> {
        let opened = self.opened(plugins, at)?;
        let ask = opened.at(&at.path);
        let listed: FilesListed =
            (opened.running.call("files.list", ask)).map_err(|e| said(at, e))?;
        Ok((listed.entries.into_iter())
            .filter(|entry| listable(&entry.name) && (all || !files::is_git_name(&entry.name)))
            .map(|entry| FsEntry {
                size: if entry.dir { 0 } else { entry.size },
                name: entry.name,
                dir: entry.dir,
                link: entry.link,
                mtime: entry.mtime,
                readonly: true,
                mode: entry.mode & 0o7777,
                id: 0,
            })
            .collect())
    }

    /// 一处现在的情况；没有的不算出错。
    pub fn stat(&self, plugins: &Plugins, at: &Inside) -> Result<FsStat> {
        let opened = self.opened(plugins, at)?;
        opened.stat(at)
    }

    /// 读一段，同 [`files::read`]。
    pub fn read(
        &self,
        plugins: &Plugins,
        at: &Inside,
        (offset, len): (u64, u64),
        whole: Option<u64>,
    ) -> Result<(FsStat, Vec<u8>)> {
        self.with_file(plugins, at, whole, |file, stat| {
            let (dir, name) = split(file);
            let (_, bytes) = files::read(&dir, &name, offset, len, None)?;
            Ok((stat, bytes))
        })?
        .map_or_else(|stat| Ok((stat, Vec::new())), Ok)
    }

    /// 取出来，交给 `use_it`（这期间不删）。比 `whole` 大的不取，`Err` 里是它的情况。
    pub fn with_file<T>(
        &self,
        plugins: &Plugins,
        at: &Inside,
        whole: Option<u64>,
        use_it: impl FnOnce(&Path, FsStat) -> Result<T>,
    ) -> Result<std::result::Result<T, FsStat>> {
        let opened = self.opened(plugins, at)?;
        let slot = lock(&opened.taken)
            .entry(at.path.clone())
            .or_default()
            .clone();
        let mut slot = lock(&slot);
        if slot.is_none() {
            let stat = opened.stat(at)?;
            if !stat.exists {
                return Err(missing(at));
            }
            if stat.dir {
                let path = shown(at);
                return Err(ApiError::new(ErrorCode::Failed, tf!("{path} 是目录", path)).into());
            }
            if whole.is_some_and(|whole| stat.size > whole) {
                return Ok(Err(stat));
            }
            *slot = Some(self.take(&opened, at, stat)?);
        }
        let Some(taken) = slot.as_mut() else {
            return Err(missing(at));
        };
        taken.used = Instant::now();
        if whole.is_some_and(|whole| taken.stat.size > whole) {
            return Ok(Err(taken.stat));
        }
        use_it(&taken.file, taken.stat).map(Ok)
    }

    /// 请插件把里面的一个文件整份取出来。
    fn take(&self, opened: &Opened, at: &Inside, mut stat: FsStat) -> Result<Taken> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = (lock(&self.dir).clone()).unwrap_or_else(|| {
            std::env::temp_dir().join(format!("kuaid-archives-{}", std::process::id()))
        });
        make_private(&dir)?;
        let room = files::space(&dir.to_string_lossy()).map_or(u64::MAX, |space| space.free);
        if room < stat.size.saturating_add(SPARE) {
            return Err(ApiError::new(ErrorCode::Failed, tr("主机磁盘空间不足")).into());
        }
        // 预览它的插件看扩展名
        let extension = (Path::new(&at.path).extension().and_then(|ext| ext.to_str()))
            .filter(|ext| ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map_or(String::new(), |ext| format!(".{ext}"));
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = dir.join(format!("{}-{n}{extension}", std::process::id()));
        std::fs::File::create(&file)?;
        // 先建好：取到一半出错的也照样删
        let mut taken = Taken {
            file,
            stat,
            used: Instant::now(),
        };
        if stat.size > 0 {
            let ask = FilesGet {
                key: opened.key.clone(),
                path: opened.path(&at.path),
                to: taken.file.to_string_lossy().into_owned(),
                limit: stat.size,
            };
            let size = || std::fs::metadata(&taken.file).map_or(0, |meta| meta.len());
            let done = (opened.running).call_moving::<serde_json::Value>("files.get", ask, size);
            done.map_err(|err| said(at, err))?;
            stat.size = size();
            taken.stat = stat;
        }
        Ok(taken)
    }

    /// 打开着的那一份：没打开、文件变了、插件重起过的打开一次。
    fn opened(&self, plugins: &Plugins, at: &Inside) -> Result<Arc<Opened>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (dir, name) = split(&at.source);
        let now = files::stat(&dir, &name)?;
        if !now.exists {
            return Err(missing(at));
        }
        let stamp = (now.mtime, now.size);
        let slot = lock(&self.open)
            .entry(at.source.clone())
            .or_default()
            .clone();
        let mut slot = lock(&slot);
        let same = slot
            .as_ref()
            .filter(|one| one.stamp == stamp && one.plugin == at.plugin);
        if let Some(one) =
            same.filter(|one| plugins.instance(&one.plugin) == Some(one.running.instance))
        {
            *lock(&one.used) = Instant::now();
            return Ok(one.clone());
        }
        // 插件重起过：还是那个 `key`
        let again = same.map(|one| one.key.clone());
        let ask = FilesOpen {
            again: again.is_some(),
            key: again.unwrap_or_else(|| format!("a{}", NEXT.fetch_add(1, Ordering::Relaxed))),
            files: at.files.clone(),
            source: at.source.to_string_lossy().into_owned(),
            by: super::by(),
        };
        let key = ask.key.clone();
        let running = plugins.get(&at.plugin).map_err(|err| said(at, err))?;
        let done: FilesOpened = running
            .call("files.open", ask)
            .map_err(|err| said(at, err))?;
        let opened = Arc::new(Opened {
            plugin: at.plugin.clone(),
            running,
            key,
            stamp,
            root: done.root,
            used: Mutex::new(Instant::now()),
            taken: Mutex::default(),
        });
        *slot = Some(opened.clone());
        Ok(opened)
    }

    /// 打开着压缩包的插件：不算闲着。
    pub fn used(&self) -> HashSet<String> {
        (lock(&self.open).values())
            .filter_map(|slot| slot.try_lock().ok()?.as_ref().map(|one| one.plugin.clone()))
            .collect()
    }

    /// 隔一阵看一遍：没人看的关掉，没人读的删掉。
    pub fn sweep(&self) {
        // 正在打开、正在读的锁着，不动它
        lock(&self.open).retain(|_, slot| {
            let Ok(one) = slot.try_lock() else {
                return true;
            };
            let Some(one) = one.as_ref() else {
                return false;
            };
            lock(&one.taken).retain(|_, taken| match taken.try_lock() {
                Ok(taken) => taken.as_ref().is_some_and(|one| one.used.elapsed() < KEEP),
                Err(_) => true,
            });
            Arc::strong_count(one) > 1 || lock(&one.used).elapsed() < IDLE
        });
    }
}

impl Opened {
    /// 里面的路径写成插件的：从它给的根算起。
    fn path(&self, path: &str) -> String {
        format!("{}/{path}", self.root.trim_end_matches('/'))
    }

    fn at(&self, path: &str) -> FilesAt {
        FilesAt {
            key: self.key.clone(),
            path: self.path(path),
        }
    }

    fn stat(&self, at: &Inside) -> Result<FsStat> {
        if at.path.is_empty() {
            return Ok(FsStat {
                exists: true,
                dir: true,
                mtime: self.stamp.0,
                readonly: true,
                ..Default::default()
            });
        }
        match (self.running).call::<FileEntry>("files.stat", self.at(&at.path)) {
            Ok(entry) => Ok(FsStat {
                exists: true,
                dir: entry.dir,
                size: if entry.dir { 0 } else { entry.size },
                mtime: entry.mtime,
                readonly: true,
                mode: entry.mode & 0o7777,
                id: 0,
            }),
            Err(err) if err.is(RpcError::MISSING) => Ok(FsStat::default()),
            Err(err) => Err(said(at, err)),
        }
    }
}

/// 名字是 `name` 的文件由谁打开（插件、`[[files]]` 的编号）：后缀最长的那个，一样长的照先后。
fn opener(known: &[(String, String, String)], name: &str) -> Option<(String, String)> {
    let name = name.to_lowercase();
    let mut best: Option<&(String, String, String)> = None;
    for one in known {
        let fits = (name.strip_suffix(one.2.as_str()))
            .and_then(|rest| rest.strip_suffix('.'))
            .is_some_and(|stem| !stem.is_empty());
        if fits && best.is_none_or(|best| one.2.len() > best.2.len()) {
            best = Some(one);
        }
    }
    best.map(|one| (one.0.clone(), one.1.clone()))
}

/// 里面的路径：每一段是一个普通的名字，不许有 `.`、`..`、控制字符。`shown` 报错用。
fn normal(parts: &[&str], shown: &str) -> Result<String> {
    match parts.iter().all(|part| listable(part)) {
        true => Ok(parts.join("/")),
        false => {
            Err(ApiError::new(ErrorCode::BadRequest, tf!("路径无效：{path}", path = shown)).into())
        }
    }
}

fn listable(name: &str) -> bool {
    sftp_listable(name) && !name.chars().any(char::is_control)
}

/// 一个文件拆成所在的目录和名字（`fr_core::files` 的写法）。
fn split(file: &Path) -> (String, String) {
    let part = |part: Option<&std::ffi::OsStr>| {
        let part = part.unwrap_or_default().to_string_lossy();
        part.into_owned()
    };
    (
        part(file.parent().map(Path::as_os_str)),
        part(file.file_name()),
    )
}

fn shown(at: &Inside) -> String {
    let source = crate::dirs::shown(&at.source.to_string_lossy());
    match at.path.is_empty() {
        true => source,
        false => format!("{source}/{}", at.path),
    }
}

fn missing(at: &Inside) -> anyhow::Error {
    ApiError::new(ErrorCode::NotFound, tf!("未找到 {path}", path = shown(at))).into()
}

/// 插件报的错写成给人看的；原话进日志。
fn said(at: &Inside, err: RpcError) -> anyhow::Error {
    if err.is(RpcError::MISSING) {
        return missing(at);
    }
    let name = &at.plugin;
    crate::daemon::log(&format!("插件 {name} 没读成压缩包：{}", err.message));
    let message = match err.code {
        RpcError::BROKEN => tr("文件已损坏或格式不符").to_string(),
        RpcError::LOCKED => tr("文件已加密，无法打开").to_string(),
        RpcError::TIMEOUT => tr("读取压缩包超时").to_string(),
        _ => tf!("无法读取压缩包：{reason}", reason = err.said()),
    };
    ApiError::new(ErrorCode::Failed, message)
        .with_details(serde_json::json!({ "plugin": name, "reason": err.message }))
        .into()
}

/// 建目录，只有自己能进：压缩包里的内容不给别人看。
fn make_private(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 照最长的后缀找谁打开() {
        let one = |plugin: &str, extension: &str| {
            (plugin.to_string(), "zip".to_string(), extension.to_string())
        };
        let known = [one("gz", "gz"), one("tar", "tar.gz"), one("late", "gz")];
        let by = |name: &str| opener(&known, name).map(|by| by.0).unwrap_or_default();
        assert_eq!(by("a.log.gz"), "gz");
        assert_eq!(by("A.Tar.GZ"), "tar");
        assert_eq!(by("a.zip"), "");
        // 只有后缀的不是压缩包
        assert_eq!(by(".gz"), "");
        assert_eq!(by("tar.gz"), "gz");
    }

    #[test]
    fn 里面的路径走不出去() {
        assert_eq!(normal(&["a", "b c"], "").unwrap(), "a/b c");
        assert_eq!(normal(&[], "").unwrap(), "");
        for bad in ["..", ".", "a\nb", "a\0"] {
            assert!(normal(&["a", bad], bad).is_err(), "{bad:?}");
        }
    }
}
