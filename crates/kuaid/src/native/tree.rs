//! 插件的目录：拷过来、列、算摘要、删。装进来的还没确认过，里面写的都不信：只认普通文件，不跟链接，读
//! 多少有上限。

use std::io::{Error, ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use fr_core::i18n::tr;
use fr_core::tf;
use sha2::{Digest as _, Sha256};

/// 装一个插件最多拷、取这么多：再大的多半是写错了来源
pub const COPY_MAX: u64 = match cfg!(test) {
    true => 64 * 1024,
    false => 1024 * 1024 * 1024,
};
/// 版本库的目录：装的时候不拷
const GIT: &str = ".git";
/// 目录里有文件被占着，改名时最多等这么久
const BUSY: Duration = Duration::from_secs(3);

/// 目录里的一项。
pub struct Item {
    /// 相对路径，`/` 分隔
    pub relative: String,
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Link,
    /// 管道、设备这些：读起来没有头
    Other,
}

impl Kind {
    fn of(kind: std::fs::FileType) -> Kind {
        match (kind.is_symlink(), kind.is_file()) {
            (true, _) => Kind::Link,
            (_, true) => Kind::File,
            _ => Kind::Other,
        }
    }
}

/// 读 `dir` 里一个不大的文件：`relative` 的每一段都得是普通的名字，一路上没有链接，不超过 `limit` 字节。
pub fn read(dir: &Path, relative: &str, limit: u64) -> std::io::Result<String> {
    let bytes = bytes(dir, relative, limit)?;
    String::from_utf8(bytes).map_err(|err| Error::new(ErrorKind::InvalidData, err))
}

/// 同 [`read`]，不是文字的。
pub fn bytes(dir: &Path, relative: &str, limit: u64) -> std::io::Result<Vec<u8>> {
    let odd = |why: &str| Error::new(ErrorKind::InvalidInput, why.to_string());
    let mut path = dir.to_path_buf();
    let mut found = None;
    for part in Path::new(relative).components() {
        let Component::Normal(name) = part else {
            return Err(odd(tr("路径无效")));
        };
        path.push(name);
        let kind = std::fs::symlink_metadata(&path)?.file_type();
        if kind.is_symlink() {
            return Err(odd(tr("不能是链接")));
        }
        found = Some(kind);
    }
    if !found.is_some_and(|kind| kind.is_file()) {
        return Err(odd(tr("不是文件")));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    match bytes.len() as u64 > limit {
        true => Err(odd(&tf!("超过 {size} KB", size = limit / 1024))),
        false => Ok(bytes),
    }
}

/// 把目录拷过去，`.git` 不拷。链接照原样拷（Windows 上不认，报错）。
pub fn copy(from: &Path, to: &Path) -> Result<(), String> {
    fn inner(from: &Path, to: &Path, left: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(to).map_err(|err| err.to_string())?;
        for entry in std::fs::read_dir(from).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            let (path, name) = (entry.path(), entry.file_name());
            if name == GIT {
                continue;
            }
            let target = to.join(&name);
            let kind = entry.file_type().map_err(|err| err.to_string())?;
            if kind.is_dir() {
                inner(&path, &target, left)?;
                continue;
            }
            match Kind::of(kind) {
                Kind::Link => copy_link(&path, &target)?,
                Kind::Other => return Err(special(&path.to_string_lossy())),
                Kind::File => {
                    let size = entry.metadata().map_err(|err| err.to_string())?.len();
                    *left = left.checked_sub(size).ok_or_else(too_big)?;
                    std::fs::copy(&path, &target).map_err(|err| err.to_string())?;
                }
            }
        }
        Ok(())
    }
    inner(from, to, &mut { COPY_MAX })
}

pub fn too_big() -> String {
    tf!(
        "目录超过 {size} GB，无法安装",
        size = COPY_MAX / (1024 * 1024 * 1024)
    )
}

/// `dir` 里的文件加起来有没有超过 `most` 字节，`.git` 里的也算。读不了的不算。
pub fn over(dir: &Path, most: u64) -> bool {
    fn inner(dir: &Path, left: u64) -> Option<u64> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.into_iter().try_fold(left, |left, entry| {
            match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                true => inner(&entry.path(), left),
                false => left.checked_sub(entry.metadata().map_or(0, |meta| meta.len())),
            }
        })
    }
    inner(dir, most).is_none()
}

fn special(path: &str) -> String {
    tf!("目录中有管道、设备等特殊文件：{path}", path = path)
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

/// 目录里的每一项，照相对路径排好。目录本身不算。`git`：`.git` 里的也算。
pub fn walk(root: &Path, git: bool) -> Result<Vec<Item>, String> {
    fn inner(root: &Path, dir: &Path, git: bool, out: &mut Vec<Item>) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            if !git && entry.file_name() == GIT {
                continue;
            }
            let path = entry.path();
            let kind = entry.file_type().map_err(|err| err.to_string())?;
            if kind.is_dir() {
                inner(root, &path, git, out)?;
                continue;
            }
            let relative = (path.strip_prefix(root).unwrap_or(&path))
                .to_string_lossy()
                .replace('\\', "/");
            out.push(Item {
                relative,
                path,
                kind: Kind::of(kind),
            });
        }
        Ok(())
    }
    let mut out = Vec::new();
    inner(root, root, git, &mut out)?;
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

/// 里面的文件一共多少字节；还没有、是空的是 None。
pub fn size(dir: &Path) -> Option<u64> {
    let items = walk(dir, true).ok().filter(|items| !items.is_empty())?;
    Some(
        (items.iter())
            .filter_map(|item| std::fs::symlink_metadata(&item.path).ok())
            .map(|meta| meta.len())
            .sum(),
    )
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    (bytes.as_ref().iter())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 目录的样子：每一项的路径、大小、建和改的时刻。没变就不用重算 [`digest`]。
pub fn stamp(dir: &Path) -> Result<String, String> {
    let mut whole = Sha256::new();
    for item in walk(dir, true)? {
        let meta = std::fs::symlink_metadata(&item.path).map_err(|err| err.to_string())?;
        let since = |at: std::io::Result<std::time::SystemTime>| {
            (at.ok())
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos())
        };
        whole.update(Sha256::digest(&item.relative));
        whole.update(meta.len().to_le_bytes());
        whole.update(since(meta.modified()).to_le_bytes());
        whole.update(since(meta.created()).to_le_bytes());
        // 改了内容又把改动时刻写回去的，这个照样变
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            whole.update(meta.ctime().to_le_bytes());
            whole.update(meta.ctime_nsec().to_le_bytes());
        }
    }
    Ok(hex(whole.finalize()))
}

/// 整个目录的摘要（SHA-256）：每一项的路径、是不是链接、内容（链接的是它指向哪）。路径、内容各算各的再合
/// 起来，一项的结尾充不了下一项的开头。有链接指到目录外面的报错。`git`：`.git` 里的也算；装之前看来源的
/// 不算，它不拷过来。
pub fn digest(dir: &Path, git: bool) -> Result<String, String> {
    let root = std::fs::canonicalize(dir).map_err(|err| err.to_string())?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut whole = Sha256::new();
    for item in walk(dir, git)? {
        let mut content = Sha256::new();
        match item.kind {
            Kind::Other => return Err(special(&item.relative)),
            Kind::Link => {
                let real = std::fs::canonicalize(&item.path);
                if !real.is_ok_and(|real| real.starts_with(&root)) {
                    return Err(tf!(
                        "目录中有指向外部的链接，无法确认：{path}",
                        path = item.relative.as_str()
                    ));
                }
                let target = std::fs::read_link(&item.path).map_err(|err| err.to_string())?;
                content.update(target.to_string_lossy().as_bytes());
            }
            Kind::File => {
                let mut file = std::fs::File::open(&item.path).map_err(|err| err.to_string())?;
                loop {
                    match file.read(&mut buffer).map_err(|err| err.to_string())? {
                        0 => break,
                        read => content.update(&buffer[..read]),
                    }
                }
            }
        }
        whole.update(Sha256::digest(&item.relative));
        whole.update([(item.kind == Kind::Link) as u8]);
        whole.update(content.finalize());
    }
    Ok(hex(whole.finalize()))
}

/// 2.24 算的整个目录的摘要：那时确认过的照它认，不用再确认一遍。
pub fn digest_before(dir: &Path) -> Result<String, String> {
    let mut whole = Sha256::new();
    for item in walk(dir, true)? {
        whole.update(item.relative.as_bytes());
        whole.update([0, (item.kind == Kind::Link) as u8]);
        match item.kind {
            Kind::Link => {
                let target = std::fs::read_link(&item.path).map_err(|err| err.to_string())?;
                whole.update(target.to_string_lossy().as_bytes());
            }
            Kind::Other => return Err(special(&item.relative)),
            Kind::File => {
                let mut file = std::fs::File::open(&item.path).map_err(|err| err.to_string())?;
                std::io::copy(&mut file, &mut whole).map_err(|err| err.to_string())?;
            }
        }
        whole.update([0]);
    }
    Ok(hex(whole.finalize()))
}

/// 开发模式的目录现在的样子：各个文件的大小和改动时刻。依赖、编译结果、样本、版本库不看
/// （`node_modules`、`target`、`samples` 和以 `.` 开头的），不然每次都要走一遍几万个文件。
pub fn watched(dir: &Path) -> String {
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
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            *sum = (sum.0 + 1, sum.1 + meta.len(), sum.2.max(modified));
        }
    }
    let mut sum = (0, 0, 0);
    inner(dir, &mut sum);
    format!("{}:{}:{}", sum.0, sum.1, sum.2)
}

/// 改一个目录的名字。Windows 上里面有文件被占着的改不了：占着的多半是刚结束的程序、扫描新文件的杀毒
/// 软件，马上就放手，隔一会儿再试。
pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let until = Instant::now() + BUSY;
    loop {
        // ERROR_ACCESS_DENIED、ERROR_SHARING_VIOLATION
        let busy =
            |err: &std::io::Error| cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32));
        match std::fs::rename(from, to) {
            Err(err) if busy(&err) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// 删一个目录。git 的对象文件在 Windows 上是只读的，先去掉只读再删。
pub fn remove(dir: &Path) {
    #[cfg(windows)]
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
    #[cfg(windows)]
    writable(dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
pub fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub fn executable(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
pub fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
pub fn set_executable(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    fn dir() -> TempDir {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        dir
    }

    #[test]
    fn 只读目录里的普通文件_限大小() {
        let dir = dir();
        std::fs::create_dir_all(dir.0.join("in/icons")).unwrap();
        std::fs::write(dir.0.join("in/icons/a.svg"), "<svg/>").unwrap();
        std::fs::write(dir.0.join("out.svg"), "<svg/>").unwrap();
        let read = |relative: &str| read(&dir.0.join("in"), relative, 6);
        assert_eq!(read("icons/a.svg").unwrap(), "<svg/>");
        assert_eq!(read("icons/./a.svg").unwrap(), "<svg/>");
        let bad = [
            "../out.svg",
            "icons/../../out.svg",
            "/etc/hostname",
            "icons",
            "",
        ];
        for bad in bad {
            assert!(read(bad).is_err(), "{bad}");
        }
        if cfg!(windows) {
            for bad in [r"\\server\share\a.svg", r"C:\a.svg", r"C:a.svg", r"\a.svg"] {
                assert_eq!(read(bad).unwrap_err().kind(), ErrorKind::InvalidInput);
            }
        }
        std::fs::write(dir.0.join("in/icons/a.svg"), "<svg />").unwrap();
        assert_eq!(
            read("icons/a.svg").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(read("b.svg").unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[test]
    fn 太大的不拷() {
        let dir = dir();
        let from = dir.0.join("from");
        std::fs::create_dir_all(from.join("sub/.git")).unwrap();
        std::fs::write(from.join("a"), vec![0; 40 * 1024]).unwrap();
        // 版本库的不拷，也不算进大小
        std::fs::write(from.join("sub/.git/big"), vec![0; 40 * 1024]).unwrap();
        copy(&from, &dir.0.join("one")).unwrap();
        assert!(!dir.0.join("one/sub/.git").exists());
        assert_eq!(
            digest(&dir.0.join("one"), true).unwrap(),
            digest(&from, false).unwrap()
        );
        std::fs::write(from.join("sub/b"), vec![0; 40 * 1024]).unwrap();
        assert!(copy(&from, &dir.0.join("two")).is_err());
    }

    #[test]
    fn 挪动内容_摘要就变() {
        let dir = dir();
        let made = |name: &str, files: [(&str, &str); 2]| {
            let one = dir.0.join(name);
            std::fs::create_dir_all(&one).unwrap();
            for (file, text) in files {
                std::fs::write(one.join(file), text).unwrap();
            }
            digest(&one, true).unwrap()
        };
        let one = made("1", [("a.txt", "x\0main.js\0\0run()"), ("main.js", "")]);
        let two = made("2", [("a.txt", "x"), ("main.js", "run()")]);
        let three = made("3", [("a.txt", "x"), ("main.js", "run()")]);
        assert_ne!(one, two);
        assert_eq!(two, three);
    }

    #[test]
    fn 换了内容_大小和改动时刻一样也看得出() {
        let dir = dir();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        // 像更新那样：另拷一份，改动时刻照旧
        let made = |name: &str, text: &str| {
            let one = dir.0.join(name);
            std::fs::create_dir_all(&one).unwrap();
            std::fs::write(one.join("a.js"), text).unwrap();
            let file = std::fs::File::options().write(true).open(one.join("a.js"));
            file.unwrap().set_modified(at).unwrap();
            one
        };
        let one = made("1", "one");
        let before = stamp(&one).unwrap();
        assert_eq!(before, stamp(&one).unwrap());
        // 系统记时刻是一格一格的
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::remove_dir_all(&one).unwrap();
        std::fs::rename(made("2", "two"), &one).unwrap();
        assert_ne!(before, stamp(&one).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn 链接和特殊文件不读() {
        let dir = dir();
        let link = |to: &str, name: &str| {
            std::os::unix::fs::symlink(to, dir.0.join(name)).unwrap();
        };
        link("/dev/zero", "plugin.toml");
        link("/etc", "etc");
        assert!(read(&dir.0, "plugin.toml", 1024).is_err());
        assert!(read(&dir.0, "etc/hostname", 1024).is_err());
        assert!(digest(&dir.0, true).is_err());
        std::fs::remove_file(dir.0.join("plugin.toml")).unwrap();
        std::fs::remove_file(dir.0.join("etc")).unwrap();
        let fifo = std::ffi::CString::new(dir.0.join("fifo").to_str().unwrap()).unwrap();
        // SAFETY：路径以 0 结尾
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        // 打开管道会一直等着
        assert!(read(&dir.0, "fifo", 1024).is_err());
        assert!(digest(&dir.0, true).is_err());
        assert!(copy(&dir.0, &dir.0.with_extension("copy")).is_err());
    }
}
