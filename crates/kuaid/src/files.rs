//! 客户端传上来的文件（往终端里发的图片、文件）：放在 `~/.kuai/drop/` 下，过期的自己清掉。
//!
//! 终端那条路只能过文字。要把图片、文件交给终端里的程序（Claude Code、Codex 这些），
//! 客户端先把文件传到这里，拿到它在服务器上的路径，再把路径贴进终端，程序自己去读。
//! 放在仓库外面：不弄脏仓库的状态。
//!
//! 文件页往仓库里传文件走的也是这里（`fs.upload` 带着 `repo`、`path`）：没传完的放在目标旁边，
//! 传完才改成正式的名字，传到一半断了不会留下半个文件顶着正式的名字。

use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, bail};
use fr_core::protocol::{ApiError, DropFile, FilePut, FilePutReply, FsExpect};

/// 传上来的文件留这么久
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// 没传完的留这么久（常驻进程换程序时来不及删，会剩下）
const KEEP_PARTIAL: Duration = Duration::from_secs(24 * 3600);
/// 文件名最长这么多个字
const MAX_NAME: usize = 80;
/// 没传完的文件叫 `.kuai-<进程号>-<序号>.part`
const PARTIAL_PREFIX: &str = ".kuai-";
const PARTIAL_SUFFIX: &str = ".part";

/// 默认放在哪：主目录下的 `.kuai/drop`。
pub fn default_dir() -> PathBuf {
    crate::dirs::kuai_root().join("drop")
}

/// 一个客户端正在传的文件。客户端断开时丢弃，没传完的跟着删掉。
pub struct Uploads {
    dir: PathBuf,
    next: u64,
    open: HashMap<String, Upload>,
}

struct Upload {
    file: File,
    part: PathBuf,
    name: String,
    received: u64,
    /// 传到仓库里的：传完放到哪、那里已经有文件时换不换、换的话它得还是什么样子（[`FilePut::expect`]）
    dest: Option<(PathBuf, bool, Option<FsExpect>)>,
}

impl Drop for Upload {
    fn drop(&mut self) {
        // 传完的已经另有一个名字指着它了，这个临时的名字不管哪种情况都删
        let _ = std::fs::remove_file(&self.part);
    }
}

impl Uploads {
    pub fn new(dir: PathBuf) -> Uploads {
        Uploads {
            dir,
            next: 1,
            open: HashMap::new(),
        }
    }

    /// 处理一条 `fs.upload`：`bytes` 是文件的下一块。
    pub fn put(&mut self, params: FilePut, bytes: &[u8]) -> Result<FilePutReply> {
        if params.abort {
            self.open.remove(&params.upload);
            return Ok(FilePutReply {
                upload: params.upload,
                ..Default::default()
            });
        }
        let id = match params.upload.is_empty() {
            true => self.begin(&params)?,
            false => params.upload,
        };
        let upload = self
            .open
            .get_mut(&id)
            .context(tr("未找到上传会话（连接已断开或上传已完成）"))?;
        if let Err(err) = upload.file.write_all(bytes) {
            // 多半是盘满了：已经收到的不留
            self.open.remove(&id);
            return Err(err).context(tr("写入文件失败"));
        }
        upload.received += bytes.len() as u64;
        let received = upload.received;
        let path = match params.done {
            true => {
                let upload = self.open.remove(&id).expect("刚才还在");
                Some(upload.finish(&self.dir)?)
            }
            false => None,
        };
        Ok(FilePutReply {
            upload: id,
            received,
            path,
        })
    }

    /// 开一个新文件，返回这次上传的编号。
    fn begin(&mut self, params: &FilePut) -> Result<String> {
        let id = format!("u{}", self.next);
        self.next += 1;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let (part, dest) = match params.repo.is_empty() {
            true => {
                create_private_dir(&self.dir)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt as _;
                    // 可能是截图、日志这类东西，只有本人能读
                    options.mode(0o600);
                }
                (self.dir.clone(), None)
            }
            false => {
                let target = fr_core::files::resolve_inside(&params.repo, &params.path)?;
                if target.is_dir() {
                    bail!(tf!("{path} 是目录", path = params.path));
                }
                if !params.overwrite && std::fs::symlink_metadata(&target).is_ok() {
                    bail!(tf!("{path} 已存在", path = params.path));
                }
                let dir = target.parent().context(tr("路径无效"))?;
                std::fs::create_dir_all(dir)
                    .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
                // 盖掉的是符号链接时写进它指向的文件：临时文件放在那边
                let beside = match params.overwrite {
                    true => fr_core::files::written_path(&target)
                        .with_context(|| tf!("无法创建 {path}", path = params.path))?,
                    false => target.clone(),
                };
                (
                    beside.parent().unwrap_or(dir).to_path_buf(),
                    Some((target, params.overwrite, params.expect)),
                )
            }
        };
        let (part, file) = create_part(&part, &options)?;
        self.open.insert(
            id.clone(),
            Upload {
                file,
                part,
                name: safe_name(&params.name),
                received: 0,
                dest,
            },
        );
        Ok(id)
    }
}

/// 没传完的文件的序号：整个常驻进程一份。原来用的是每条连接自己从 u1 数起的上传编号，两个客户端
/// 同时往同一个目录传就撞名：后来的先删掉前一个正在写的文件再建，前一个传完时发布的是后一个的内容，
/// 或者整个丢掉。
static NEXT_PART: AtomicU64 = AtomicU64::new(1);

/// 在 `dir` 里独占地建一个没传完的文件 `.kuai-<进程号>-<序号>.part`。名字已经有东西了（上一个同
/// 进程号的进程剩下的）就换个序号，不删它：剩下的过一天由 [`sweep`] 清掉。
fn create_part(dir: &Path, options: &OpenOptions) -> Result<(PathBuf, File)> {
    for _ in 0..100 {
        let seq = NEXT_PART.fetch_add(1, Ordering::Relaxed);
        let part = dir.join(format!(
            "{PARTIAL_PREFIX}{}-{seq}{PARTIAL_SUFFIX}",
            std::process::id()
        ));
        match options.open(&part) {
            Ok(file) => return Ok((part, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| tf!("无法创建 {path}", path = part.display()));
            }
        }
    }
    bail!(tf!("无法在 {dir} 中创建临时文件", dir = dir.display()))
}

impl Upload {
    /// 传完了：给它起正式的名字，返回完整路径。重名的在后面加 -2、-3……
    fn finish(self, dir: &Path) -> Result<String> {
        self.file.sync_all().context(tr("写入文件失败"))?;
        if let Some((target, overwrite, expect)) = &self.dest {
            let shown = target.to_string_lossy().into_owned();
            // 上传的这段时间里别人改了、删了：不换（临时文件在丢弃时删掉）
            if *overwrite
                && let Some(expect) = expect
                && !fr_core::files::unchanged(target, *expect)
            {
                bail!(tf!("{path} 已被修改，未覆盖", path = shown));
            }
            let placed = match overwrite {
                true => fr_core::files::written_path(target)
                    .and_then(|real| fr_core::files::place_over(&self.part, &real)),
                // 再起一个名字指向同一个文件：传的这段时间里别人建了同名的，不盖掉它
                false => std::fs::hard_link(&self.part, target).or_else(|err| match err.kind() {
                    ErrorKind::AlreadyExists => Err(err),
                    // 这个文件系统不支持硬链接：用不覆盖的改名（一步完成，不是先看再改）
                    _ => fr_core::files::rename_noreplace(&self.part, target),
                }),
            };
            placed.with_context(|| tf!("无法保存到 {path}", path = shown))?;
            return Ok(shown);
        }
        let (stem, ext) = match self.name.rfind('.') {
            Some(dot) if dot > 0 => self.name.split_at(dot),
            _ => (self.name.as_str(), ""),
        };
        for n in 1..1000 {
            let name = match n {
                1 => self.name.clone(),
                n => format!("{stem}-{n}{ext}"),
            };
            let path = dir.join(name);
            // 再起一个名字指向同一个文件：已经有这个名字的话会失败，不会盖掉别人的
            match std::fs::hard_link(&self.part, &path) {
                Ok(()) => return Ok(path.to_string_lossy().into_owned()),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err)
                        .with_context(|| tf!("无法保存到 {path}", path = path.display()));
                }
            }
        }
        bail!(tf!("同名文件过多：{name}", name = self.name))
    }
}

fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// 把客户端给的文件名变成能直接贴进 shell 的：只留最后一段，字母（含中文）、数字和 `._-+@=,`
/// 以外的都换成下划线，这样路径里没有空格和引号，贴进终端不用再加引号。
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut safe: String = last
        .chars()
        .map(|c| match c {
            c if c.is_alphanumeric() => c,
            '.' | '_' | '-' | '+' | '@' | '=' | ',' => c,
            _ => '_',
        })
        .collect();
    // 不要隐藏文件，也不要看起来像命令选项的
    let trimmed = safe.trim_start_matches(['.', '-']);
    if trimmed.len() != safe.len() {
        safe = trimmed.to_string();
    }
    if safe.is_empty() || safe.chars().all(|c| c == '_') {
        return "file".into();
    }
    // 太长的截掉中间，扩展名留着
    let count = safe.chars().count();
    if count > MAX_NAME {
        let ext: String = match safe.rfind('.') {
            Some(dot) if safe[dot..].chars().count() <= 12 => safe[dot..].to_string(),
            _ => String::new(),
        };
        let keep = MAX_NAME - ext.chars().count();
        let stem: String = safe.chars().take(keep).collect();
        safe = format!("{stem}{ext}");
    }
    safe
}

/// 没传完的那种临时文件。
fn is_partial(name: &str) -> bool {
    name.starts_with(PARTIAL_PREFIX) && name.ends_with(PARTIAL_SUFFIX)
}

/// `drop.list`：传上来的文件，新的在前；没传完的不算。
pub fn list(dir: &Path) -> Vec<DropFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<DropFile> = (entries.flatten())
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(|meta| meta.is_file())?;
            let name = entry.file_name().into_string().ok()?;
            if is_partial(&name) {
                return None;
            }
            let modified = (meta.modified().ok())
                .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            Some(DropFile {
                path: crate::dirs::shown(&entry.path().to_string_lossy()),
                name,
                size: meta.len(),
                modified,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    files
}

/// `drop.delete`：删掉一个传上来的文件。只认这个目录里直接放着的、传完了的：名字只能是一段普通的
/// 文件名（Windows 上 `C:x` 这种带盘符的、设备名、带冒号的数据流都不算，`join` 会把它接到别处去）。
pub fn delete(dir: &Path, name: &str) -> Result<()> {
    let plain = !name.is_empty() && !name.contains(['/', '\\']) && !is_partial(name);
    let path = match plain {
        true => fr_core::files::resolve(&dir.to_string_lossy(), name).ok(),
        false => None,
    };
    let Some(path) = path.filter(|path| path.parent() == Some(dir) && path.is_file()) else {
        return Err(ApiError::not_found(tf!("未找到文件：{path}", path = name)));
    };
    std::fs::remove_file(&path).with_context(|| tf!("无法删除 {path}", path = path.display()))
}

/// 清掉过期的：传好的文件留 [`KEEP`]，没传完的留 [`KEEP_PARTIAL`]。常驻进程启动时和之后隔一阵调用。
pub fn sweep(dir: &Path) {
    sweep_at(dir, SystemTime::now());
}

fn sweep_at(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let partial = is_partial(&name);
        let keep = if partial { KEEP_PARTIAL } else { KEEP };
        let age = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if age.is_some_and(|age| age > keep) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

    /// 没人用的端口，不在系统随手分配的那一段里（Linux 从 32768 起）：同时跑的别的测试不会碰巧分到它。
    pub(crate) fn spare_port() -> u16 {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        let from = 16_000 + (std::process::id() % 8_000) as u16;
        loop {
            let port = from + NEXT.fetch_add(1, Ordering::Relaxed);
            if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
                return port;
            }
        }
    }

    /// 测试用的临时目录，丢弃时删掉。
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new() -> TempDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kuaid-files-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            TempDir(dir)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 覆盖同名文件：可执行权限照原来的；是符号链接的写进它指向的文件，链接留着。
    #[cfg(unix)]
    #[test]
    fn 覆盖时权限和链接照原来的() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = TempDir::new();
        let repo = temp.0.join("repo");
        let bin = temp.0.join("bin");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        for file in [repo.join("a.sh"), bin.join("real.sh")] {
            std::fs::write(&file, "old").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o750)).unwrap();
        }
        std::os::unix::fs::symlink(bin.join("real.sh"), repo.join("link.sh")).unwrap();
        let mut uploads = Uploads::new(temp.0.join("drop"));
        for name in ["a.sh", "link.sh"] {
            let ask = FilePut {
                repo: repo.to_string_lossy().into_owned(),
                path: name.into(),
                overwrite: true,
                done: true,
                ..Default::default()
            };
            let path = uploads.put(ask, b"new").unwrap().path.unwrap();
            assert!(path.ends_with(name), "{path}");
        }
        for file in [repo.join("a.sh"), bin.join("real.sh")] {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o750, "{}", file.display());
        }
        let link = std::fs::symlink_metadata(repo.join("link.sh")).unwrap();
        assert!(link.file_type().is_symlink());
        for dir in [&repo, &bin] {
            let left = std::fs::read_dir(dir).unwrap().flatten();
            assert_eq!(
                left.filter(|e| e.path().extension().is_some_and(|x| x == "part"))
                    .count(),
                0
            );
        }
    }

    fn first(name: &str) -> FilePut {
        FilePut {
            name: name.into(),
            ..Default::default()
        }
    }

    fn more(upload: &str, done: bool) -> FilePut {
        FilePut {
            upload: upload.into(),
            done,
            ..Default::default()
        }
    }

    #[test]
    fn 删除只认接收目录里的一段文件名() {
        let base = TempDir::new();
        let dir = base.0.join("drops");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        std::fs::write(base.0.join("outside.txt"), b"keep").unwrap();
        for bad in [
            "",
            "..",
            ".",
            "../outside.txt",
            r"..\outside.txt",
            "sub/a.png",
        ] {
            assert!(delete(&dir, bad).is_err(), "{bad:?}");
        }
        // Windows：带盘符的相对路径、数据流、设备名都不是这个目录里的文件名
        #[cfg(windows)]
        for bad in ["C:outside.txt", "a.png:stream", "NUL", "CON.txt"] {
            assert!(delete(&dir, bad).is_err(), "{bad:?}");
        }
        assert!(base.0.join("outside.txt").exists());
        delete(&dir, "a.png").unwrap();
        assert!(!dir.join("a.png").exists());
    }

    #[test]
    fn 文件名变成能直接贴进_shell_的() {
        assert_eq!(
            safe_name("截图 2026-11-12 (1).png"),
            "截图_2026-11-12__1_.png"
        );
        assert_eq!(safe_name(r"C:\Users\me\a b.txt"), "a_b.txt");
        assert_eq!(safe_name("/etc/../x'y\"z;$(rm).sh"), "x_y_z___rm_.sh");
        assert_eq!(safe_name("..hidden"), "hidden");
        assert_eq!(safe_name("-rf"), "rf");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("???"), "file");
        assert_eq!(safe_name("a/"), "file");
        let long = format!("{}.mp4", "长".repeat(200));
        let safe = safe_name(&long);
        assert_eq!(safe.chars().count(), MAX_NAME);
        assert!(safe.ends_with(".mp4"));
    }

    #[test]
    fn 一块块传上来_传完才有正式的名字() {
        let dir = TempDir::new();
        let mut uploads = Uploads::new(dir.0.clone());
        let reply = uploads.put(first("a b.txt"), b"hello ").unwrap();
        assert_eq!((reply.received, reply.path.clone()), (6, None));
        assert_eq!(dir.names().len(), 1, "这时只有没传完的那个");
        assert!(dir.names()[0].ends_with(PARTIAL_SUFFIX));
        let reply = uploads.put(more(&reply.upload, false), b"wor").unwrap();
        assert_eq!(reply.received, 9);
        let reply = uploads.put(more(&reply.upload, true), b"ld").unwrap();
        assert_eq!(reply.received, 11);
        let path = PathBuf::from(reply.path.unwrap());
        assert_eq!(path, dir.0.join("a_b.txt"));
        assert_eq!(std::fs::read(&path).unwrap(), b"hello world");
        assert_eq!(dir.names(), ["a_b.txt"]);
        // 传完以后这个编号就不在了
        assert!(uploads.put(more(&reply.upload, true), b"x").is_err());
    }

    #[test]
    fn 一块就传完的_和空文件() {
        let dir = TempDir::new();
        let mut uploads = Uploads::new(dir.0.clone());
        let mut whole = first("one.png");
        whole.done = true;
        let reply = uploads.put(whole, b"png").unwrap();
        assert_eq!(std::fs::read(reply.path.unwrap()).unwrap(), b"png");
        let mut empty = first("empty");
        empty.done = true;
        let reply = uploads.put(empty, b"").unwrap();
        assert_eq!(std::fs::read(reply.path.unwrap()).unwrap(), b"");
    }

    #[test]
    fn 重名的换个名字_不盖掉原来的() {
        let dir = TempDir::new();
        let mut uploads = Uploads::new(dir.0.clone());
        let mut paths = Vec::new();
        for content in [&b"1"[..], b"2", b"3"] {
            let mut put = first("shot.png");
            put.done = true;
            paths.push(uploads.put(put, content).unwrap().path.unwrap());
        }
        assert_eq!(dir.names(), ["shot-2.png", "shot-3.png", "shot.png"]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"1");
        assert_eq!(std::fs::read(&paths[2]).unwrap(), b"3");
        // 没有扩展名的
        for _ in 0..2 {
            let mut put = first("LICENSE");
            put.done = true;
            uploads.put(put, b"x").unwrap();
        }
        assert!(dir.names().contains(&"LICENSE-2".to_string()));
    }

    #[test]
    fn 两个客户端同时往同一个目录传_各是各的() {
        let dir = TempDir::new();
        // 两条连接各有一份，上传编号都从 u1 起
        let (mut one, mut two) = (Uploads::new(dir.0.clone()), Uploads::new(dir.0.clone()));
        let a = one.put(first("a.txt"), b"from ").unwrap();
        let b = two.put(first("b.txt"), b"other ").unwrap();
        assert_eq!(a.upload, b.upload, "编号一样");
        assert_eq!(dir.names().len(), 2, "没传完的文件不是同一个");
        let a = one.put(more(&a.upload, true), b"one").unwrap();
        let b = two.put(more(&b.upload, true), b"two").unwrap();
        assert_eq!(std::fs::read(a.path.unwrap()).unwrap(), b"from one");
        assert_eq!(std::fs::read(b.path.unwrap()).unwrap(), b"other two");
        assert_eq!(dir.names(), ["a.txt", "b.txt"]);
    }

    #[test]
    fn 不传了_或者客户端断开_没传完的删掉() {
        let dir = TempDir::new();
        let mut uploads = Uploads::new(dir.0.clone());
        let a = uploads.put(first("a.bin"), b"123").unwrap().upload;
        let b = uploads.put(first("b.bin"), b"456").unwrap().upload;
        assert_ne!(a, b);
        assert_eq!(dir.names().len(), 2);
        let abort = FilePut {
            upload: a.clone(),
            abort: true,
            ..Default::default()
        };
        uploads.put(abort, b"").unwrap();
        assert_eq!(dir.names().len(), 1);
        assert!(uploads.put(more(&a, true), b"").is_err());
        // 客户端断开
        drop(uploads);
        assert!(dir.names().is_empty());
    }

    #[test]
    fn 过期的清掉() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let now = SystemTime::now();
        let aged = |name: &str, age: Duration| {
            let path = dir.0.join(name);
            let file = File::create(&path).unwrap();
            file.set_modified(now - age).unwrap();
        };
        let day = Duration::from_secs(24 * 3600);
        aged("新的.png", day);
        aged("旧的.png", 8 * day);
        aged(".kuai-1-u1.part", day / 2);
        aged(".kuai-1-u2.part", 2 * day);
        std::fs::create_dir(dir.0.join("子目录")).unwrap();
        sweep_at(&dir.0, now);
        assert_eq!(dir.names(), [".kuai-1-u1.part", "子目录", "新的.png"]);
        // 目录不在也没事
        sweep(&dir.0.join("没有"));
    }
}
