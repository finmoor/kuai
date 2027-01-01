//! 仓库目录里的文件操作（文件页用）：列目录、读、写、新建、改名、删除。
//!
//! 本机仓库由客户端直接调用，服务器上的仓库由 kuaid 调用，两边是同一份代码。
//!
//! 路径都相对仓库根、用 `/` 分隔（空字符串是仓库根），不能带 `.`、`..`，也不能是绝对路径：
//! 文件页只管仓库里的东西。这不是安全边界（仓库里的符号链接可以指到外面，用户自己也有终端），
//! 只是防着拼错路径改到别处去。
//!
//! Git 的数据目录 `.git`（[`is_git_name`]）文件页不列、不写：新建、改名、上传时界面就拒绝。
//! 映射到本机的盘要看得到、改得了它（盘上的 git 命令要用），那几个操作不拦。

use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};

use crate::i18n::tr;
#[cfg(any(windows, unix))]
use crate::protocol::FsSpace;
use crate::protocol::{FsEntry, FsExpect, FsStat, FsWrite, FsWritten, SubRepos};
use crate::tf;

/// 一次最多读这么多字节；更大的文件分几次读。
pub const READ_MAX: u64 = 4 << 20;

/// 相对仓库根的路径在磁盘上是哪。
pub fn resolve(repo: &str, path: &str) -> Result<PathBuf> {
    if repo.is_empty() {
        bail!(tr("未指定仓库"));
    }
    // 名字里有认不出的字节（不是 UTF-8 的文件名，列目录时换成了 U+FFFD）：照这个名字找不到真的
    // 那个，碰巧和别的文件同名还会改错
    if path.contains(char::REPLACEMENT_CHARACTER) {
        bail!("{}", tf!("文件名不是 UTF-8 编码：{path}", path));
    }
    let mut full = PathBuf::from(repo);
    for part in path.split('/').filter(|part| !part.is_empty()) {
        // 一段只能是一个普通的名字：`..`、盘符、（Windows 上的）反斜杠都不行
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) if name == part && !win32_special(part) => {
                full.push(part)
            }
            _ => bail!("{}", tf!("路径无效：{path}", path)),
        }
    }
    Ok(full)
}

/// Windows 上有特殊意思、不是普通文件的名字：设备名（CON、NUL、COM1，带不带扩展名都是）、
/// 带冒号的（`文件:流` 是文件的数据流）、结尾是点或空格的（系统会去掉，成了另一个文件的别名）。
fn win32_special(part: &str) -> bool {
    cfg!(windows) && windows_reserved(part)
}

/// 见 [`win32_special`]，不管自己跑在哪。
pub(crate) fn windows_reserved(part: &str) -> bool {
    if part.contains(':') || part.ends_with(['.', ' ']) {
        return true;
    }
    let stem = part.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (upper.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.as_bytes()[3].is_ascii_digit()
        && upper.as_bytes()[3] != b'0')
}

/// 同 [`resolve`]，但不能是仓库根（改名、删除、写文件用）。
pub fn resolve_inside(repo: &str, path: &str) -> Result<PathBuf> {
    if path.split('/').all(str::is_empty) {
        bail!("{}", tf!("路径无效：{path}", path));
    }
    resolve(repo, path)
}

fn mtime(meta: &Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_millis() as u64)
}

fn stat_of(meta: &Metadata, full: &Path) -> FsStat {
    FsStat {
        exists: true,
        dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        mtime: mtime(meta),
        readonly: readonly(meta, full),
        mode: mode_of(meta),
        id: identity(meta),
        sum: 0,
    }
}

/// 同 [`stat_of`]，用打开着的 `file`：Windows 上身份只能从句柄取。
fn stat_of_file(file: &File, full: &Path) -> std::io::Result<FsStat> {
    let stat = stat_of(&file.metadata()?, full);
    #[cfg(windows)]
    let stat = {
        let info = winapi_util::file::information(file)?;
        FsStat {
            id: (info.volume_serial_number().rotate_left(32) ^ info.file_index()).max(1),
            ..stat
        }
    };
    Ok(stat)
}

/// 打开着的 `file` 的身份（见 [`FsStat::id`]）：同一个路径换成了别的文件就不一样。取不到是 0。
pub fn file_id(file: &File) -> u64 {
    stat_of_file(file, Path::new("")).map_or(0, |stat| stat.id)
}

/// 文件身份（见 [`FsStat::id`]）。Windows 上从元数据取不到，是 0。
#[cfg(unix)]
fn identity(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    (meta.dev().rotate_left(32) ^ meta.ino()).max(1)
}

#[cfg(not(unix))]
fn identity(_: &Metadata) -> u64 {
    0
}

/// 打开着的 `file` 还是身份为 `id` 的那个文件（0 不查）。不是就报「句柄已失效」（Linux 的
/// `ESTALE`、Windows 的 `ERROR_FILE_INVALID`）：映射盘上开着旧文件的程序，主机上这个路径已换成
/// 别的文件，写进去会写坏新文件。
fn check_identity(file: &File, full: &Path, id: u64) -> std::io::Result<()> {
    if id == 0 {
        return Ok(());
    }
    let now = stat_of_file(file, full)?.id;
    if now == 0 || now == id {
        return Ok(());
    }
    #[cfg(unix)]
    let code = libc::ESTALE;
    #[cfg(windows)]
    let code = 1006; // ERROR_FILE_INVALID
    // 浏览器里（WebAssembly）没有文件，走不到这里
    #[cfg(not(any(unix, windows)))]
    let code = 116;
    Err(std::io::Error::from_raw_os_error(code))
}

/// 权限位；Windows 上没有，是 0。
#[cfg(unix)]
fn mode_of(meta: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn mode_of(_: &Metadata) -> u32 {
    0
}

/// 这个用户写不了它（目录：在里面建、删不了）。Linux 上按这个用户实际的权限问系统：root 的
/// 644 文件只看权限位算可写，别的用户其实写不了，映射盘上的程序打开它追加时原来不报错，写不进去
/// 只在 Kuai 里提示一句。Windows 上看只读属性。
#[cfg(unix)]
fn readonly(meta: &Metadata, full: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    match std::ffi::CString::new(full.as_os_str().as_bytes()) {
        // SAFETY: 传的是以 0 结尾的路径，只读不写
        Ok(path) => unsafe { libc::access(path.as_ptr(), libc::W_OK) != 0 },
        Err(_) => meta.permissions().readonly(),
    }
}

#[cfg(not(unix))]
fn readonly(meta: &Metadata, _full: &Path) -> bool {
    meta.permissions().readonly()
}

fn stat_at(full: &Path) -> Result<FsStat> {
    match fs::metadata(full) {
        Ok(meta) => Ok(stat_of(&meta, full)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(FsStat::default()),
        Err(err) => Err(err).with_context(|| tf!("无法读取 {path}", path = full.display())),
    }
}

/// 内容的散列（[`FsStat::sum`]）：53 位，网页里的数存得下；不会是 0。
pub fn sum_of(bytes: &[u8]) -> u64 {
    let whole = Sha256::digest(bytes);
    let head = whole
        .iter()
        .take(8)
        .fold(0, |sum, byte| (sum << 8) | u64::from(*byte));
    (head >> 11).max(1)
}

/// 磁盘上的 `full` 还是 `expect` 那个样子（在，修改时间、大小都一样；记过内容的，内容也一样）。读不了算不是。
pub fn unchanged(full: &Path, expect: FsExpect) -> bool {
    stat_at(full).is_ok_and(|now| same(full, &now, expect))
}

/// `full` 现在是 `now`，是不是还是 `expect` 那个样子。
fn same(full: &Path, now: &FsStat, expect: FsExpect) -> bool {
    let alike = now.exists && now.mtime == expect.mtime && now.size == expect.size;
    alike && (expect.sum == 0 || fs::read(full).is_ok_and(|bytes| sum_of(&bytes) == expect.sum))
}

/// 是不是 Git 的数据目录的名字。照 git 自己的认法（core.protectNTFS、core.protectHFS，所有平台
/// 默认都开）：不分大小写，Windows 会去掉的结尾的点和空格不算，8.3 短名 `GIT~1` 也是。
pub fn is_git_name(name: &str) -> bool {
    name.trim_end_matches(['.', ' '])
        .eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case("git~1")
}

/// 本机网页服务、Markdown 预览用：`path` 跟着符号链接（Windows 上还有联接这类重解析点）走到底以后
/// 真正在哪。还在仓库里、不在 Git 的数据目录里才给，返回那个真实的路径；什么都没有（包括指向的东西
/// 不在了的链接）是 `None`。
///
/// 文件页别的操作不用它：仓库里的链接指到外面是用户自己放的（见模块说明）；可网页里的脚本、
/// Markdown 里的图片是仓库的内容，不可信，不能借链接读到仓库外面去。
pub fn confined(repo: &str, path: &str) -> Result<Option<PathBuf>> {
    let full = resolve(repo, path)?;
    let real = match fs::canonicalize(&full) {
        Ok(real) => real,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| tf!("无法读取 {path}", path = full.display()));
        }
    };
    let root = fs::canonicalize(repo).with_context(|| tf!("无法读取 {path}", path = repo))?;
    inside_root(&root, &real, path)?;
    Ok(Some(real))
}

/// `real`（已经走到底的路径）在 `root`（同样走到底的仓库根）里、不在 `.git` 里。
fn inside_root(root: &Path, real: &Path, path: &str) -> Result<()> {
    let Ok(rest) = real.strip_prefix(root) else {
        bail!("{}", tf!("{path} 指向仓库以外", path));
    };
    let in_git = rest.components().any(|part| match part {
        Component::Normal(name) => is_git_name(&name.to_string_lossy()),
        _ => false,
    });
    if in_git {
        bail!("{}", tf!("{path} 在 Git 的数据目录中", path));
    }
    Ok(())
}

/// 同 [`stat`]，但只认仓库里的（[`confined`]）。
pub fn stat_confined(repo: &str, path: &str) -> Result<FsStat> {
    match confined(repo, path)? {
        Some(real) => stat_at(&real),
        None => Ok(FsStat::default()),
    }
}

/// 同 [`read`]，但只读仓库里的普通文件（[`confined`]）：命名管道、设备打开就会一直等着，不读。
pub fn read_confined(
    repo: &str,
    path: &str,
    offset: u64,
    len: u64,
    whole: Option<u64>,
) -> Result<(FsStat, Vec<u8>)> {
    if path.split('/').all(str::is_empty) {
        bail!("{}", tf!("路径无效：{path}", path));
    }
    let Some(real) = confined(repo, path)? else {
        bail!("{}", tf!("未找到 {path}", path));
    };
    let meta =
        fs::metadata(&real).with_context(|| tf!("无法读取 {path}", path = real.display()))?;
    if meta.is_dir() {
        bail!("{}", tf!("{path} 是目录", path));
    }
    if !meta.is_file() {
        bail!("{}", tf!("{path} 不是普通文件", path));
    }
    read_at(&real, path, offset, len, whole)
}

/// 同 [`list`]，但只列仓库里的目录（[`confined`]）；里面指到仓库外、`.git` 里的链接照样列出名字，
/// 不说指向的东西有多大、什么时候改的（当成指向的东西不在了）。
pub fn list_confined(repo: &str, dir: &str) -> Result<Vec<FsEntry>> {
    let Some(real) = confined(repo, dir)? else {
        bail!("{}", tf!("未找到 {path}", path = dir));
    };
    let root = fs::canonicalize(repo).with_context(|| tf!("无法读取 {path}", path = repo))?;
    list_at(&real, false, Some(&root))
}

/// 列出一层：文件和目录都列，`.git` 不列。顺序不保证，由界面排。
pub fn list(repo: &str, dir: &str) -> Result<Vec<FsEntry>> {
    list_with(repo, dir, false)
}

/// 同 [`list`]；`all` 为真时 `.git` 也列（映射到本机的盘上要看得到它）。
pub fn list_with(repo: &str, dir: &str, all: bool) -> Result<Vec<FsEntry>> {
    list_at(&resolve(repo, dir)?, all, None)
}

/// 列出 `full` 这一层。`confine` 是仓库根（走到底的）时，指到它外面的链接不跟过去。
fn list_at(full: &Path, all: bool, confine: Option<&Path>) -> Result<Vec<FsEntry>> {
    let entries =
        fs::read_dir(full).with_context(|| tf!("无法读取 {path}", path = full.display()))?;
    let mut listed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !all && is_git_name(&name) {
            continue;
        }
        let link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let followed = || {
            let real = fs::canonicalize(entry.path()).ok()?;
            match confine {
                Some(root) if inside_root(root, &real, &name).is_err() => None,
                _ => fs::metadata(real).ok(),
            }
        };
        // 符号链接看它指向的；指向的东西不在了就当成一个空文件
        let meta = match link {
            true => followed(),
            false => entry.metadata().ok(),
        };
        let stat = meta
            .as_ref()
            .map(|meta| stat_of(meta, &entry.path()))
            .unwrap_or_default();
        listed.push(FsEntry {
            name,
            dir: stat.dir,
            link,
            size: stat.size,
            mtime: stat.mtime,
            readonly: stat.readonly,
            mode: stat.mode,
            id: stat.id,
        });
    }
    Ok(listed)
}

/// 一个路径现在的情况；什么都没有不算出错。
pub fn stat(repo: &str, path: &str) -> Result<FsStat> {
    stat_at(&resolve(repo, path)?)
}

/// 从 `offset` 起读最多 `len` 字节（不超过 [`READ_MAX`]），连同文件现在的情况一起返回。
/// 给了 `whole` 而文件比它大时不读，字节是空的：调用方看大小就知道太大了。
pub fn read(
    repo: &str,
    path: &str,
    offset: u64,
    len: u64,
    whole: Option<u64>,
) -> Result<(FsStat, Vec<u8>)> {
    read_at(&resolve_inside(repo, path)?, path, offset, len, whole)
}

/// [`read`] 读磁盘上的 `full`（`path` 是相对仓库根的写法，报错用）。
fn read_at(
    full: &Path,
    path: &str,
    offset: u64,
    len: u64,
    whole: Option<u64>,
) -> Result<(FsStat, Vec<u8>)> {
    let unreadable = || tf!("无法读取 {path}", path = full.display());
    let mut file = File::open(full).with_context(unreadable)?;
    let mut stat = stat_of(&file.metadata().with_context(unreadable)?, full);
    if stat.dir {
        bail!("{}", tf!("{path} 是目录", path));
    }
    if whole.is_some_and(|whole| stat.size > whole) {
        return Ok((stat, Vec::new()));
    }
    let len = len.min(READ_MAX);
    let mut bytes = Vec::with_capacity(len.min(stat.size.saturating_sub(offset)) as usize);
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .with_context(unreadable)?;
    }
    file.take(len)
        .read_to_end(&mut bytes)
        .with_context(unreadable)?;
    if offset == 0 && bytes.len() as u64 == stat.size {
        stat.sum = sum_of(&bytes);
    }
    Ok((stat, bytes))
}

/// 把文件刷到磁盘上（fsync：内容连同大小、修改时间），返回它现在的情况。映射盘上的程序要求
/// 刷盘（`FlushFileBuffers`）时用；平常的写入不刷，和本机的文件一样交给系统。
pub fn sync(repo: &str, path: &str) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法写入 {path}", path = full.display());
    // Windows 上刷盘要有写权限；不新建、不截断
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&full)
        .with_context(failed)?;
    file.sync_all().with_context(failed)?;
    Ok(stat_of(&file.metadata().with_context(failed)?, &full))
}

/// 写一个文件（整个换掉）。见 [`FsWrite`]。
pub fn write(params: &FsWrite, bytes: &[u8]) -> Result<FsWritten> {
    let full = resolve_inside(&params.repo, &params.path)?;
    let current = stat_at(&full)?;
    if current.dir {
        bail!("{}", tf!("{path} 是目录", path = params.path));
    }
    let exists = || tf!("{path} 已存在", path = params.path);
    if params.create && current.exists {
        bail!("{}", exists());
    }
    let changed = |now: &FsStat| (params.expect).is_some_and(|expect| !same(&full, now, expect));
    if changed(&current) {
        return Ok(FsWritten {
            conflict: true,
            stat: current,
        });
    }
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)
            .with_context(|| tf!("无法创建 {path}", path = parent.display()))?;
    }
    // 写临时文件的这一会儿别人改了、删了：不换（窗口缩到改名之前那一下）
    let unchanged = || stat_at(&full).is_ok_and(|now| !changed(&now));
    match replace(&full, bytes, params.create, unchanged) {
        Ok(true) => {}
        Ok(false) => {
            return Ok(FsWritten {
                conflict: true,
                stat: stat_at(&full)?,
            });
        }
        Err(err) if params.create && err.kind() == ErrorKind::AlreadyExists => {
            bail!("{}", exists())
        }
        Err(err) => {
            return Err(err).with_context(|| tf!("无法写入 {path}", path = full.display()));
        }
    }
    Ok(FsWritten {
        conflict: false,
        stat: FsStat {
            sum: sum_of(bytes),
            ..stat_at(&full)?
        },
    })
}

/// 临时文件的序号：同一个进程里两个客户端同时存同一个文件也不会撞。
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

/// 在 `target` 旁边独占地建一个临时文件：那个名字已经有东西了就换个序号，不截断、不顺着别人放的
/// 链接写，也不会删掉不是自己建的。
fn create_temp(target: &Path) -> std::io::Result<(PathBuf, File)> {
    for _ in 0..100 {
        let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        // 不带原名：Linux 上一个名字最多 255 字节，长的原名再加几个字就建不成
        let temp = target.with_file_name(format!(".kuai-{}-{seq}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => return Ok((temp, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// 写符号链接时真正要写的文件：它指向的那个。指向的东西不在了（悬空的链接）照链接里写的位置建，
/// 相对的按链接所在的目录算；不是链接就是它自己。
pub fn written_path(target: &Path) -> std::io::Result<PathBuf> {
    let is_link = fs::symlink_metadata(target).is_ok_and(|meta| meta.file_type().is_symlink());
    if !is_link {
        return Ok(target.to_path_buf());
    }
    match fs::canonicalize(target) {
        Ok(path) => Ok(path),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let pointed = fs::read_link(target)?;
            Ok(match target.parent() {
                Some(dir) if pointed.is_relative() => dir.join(pointed),
                _ => pointed,
            })
        }
        Err(err) => Err(err),
    }
}

/// 把 `target` 的内容整个换成 `bytes`：先写到旁边的临时文件再改名，写到一半出错原来的还在。
/// 权限（和 Linux 上的属主）照原来的；是符号链接就写到它指向的文件，链接留着。
///
/// 改名之前问一遍 `unchanged`，假的话不换，返回 false。`create`：目标得还不在，这期间别人建了
/// 同名的也不盖掉（报 AlreadyExists）。
///
/// 换不了时的退路是直接写进原文件（目录里不让建文件但文件本身能写，Windows 上别的程序开着它不让
/// 换）：会先截短原文件，写到一半失败（盘满）原来的内容就没了，所以只在换不了时才走；改名失败时
/// 新内容的临时文件留着，报错里写它在哪。
fn replace(
    target: &Path,
    bytes: &[u8],
    create: bool,
    unchanged: impl Fn() -> bool,
) -> std::io::Result<bool> {
    let target = written_path(target)?;
    let existing = fs::metadata(&target).ok();
    let staged = create_temp(&target).and_then(|(temp, mut file)| {
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        match written {
            Ok(()) => Ok(temp),
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&temp);
                Err(err)
            }
        }
    });
    let temp = match staged {
        Ok(temp) => temp,
        // 目录里不让建文件，但文件本身能写：直接写
        Err(err) if err.kind() == ErrorKind::PermissionDenied && existing.is_some() && !create => {
            if !unchanged() {
                return Ok(false);
            }
            return fs::write(&target, bytes).map(|()| true);
        }
        Err(err) => return Err(err),
    };
    if let Some(meta) = &existing {
        keep_like(&temp, meta);
    }
    if !unchanged() {
        let _ = fs::remove_file(&temp);
        return Ok(false);
    }
    let placed = match create {
        true => rename_noreplace(&temp, &target),
        false => fs::rename(&temp, &target),
    };
    let Err(err) = placed else {
        return Ok(true);
    };
    if create || existing.is_none() {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    // 换不掉（Windows 上别的程序正开着它）：退一步直接写
    match fs::write(&target, bytes) {
        Ok(()) => {
            let _ = fs::remove_file(&temp);
            Ok(true)
        }
        Err(direct) => Err(std::io::Error::new(
            direct.kind(),
            tf!(
                "{err}；新内容留在 {temp}",
                err = direct,
                temp = temp.display()
            ),
        )),
    }
}

/// 另存、导出到本机选的位置：先写到旁边再换，写到一半出错（盘满）原来的文件还在（见 [`replace`]）。
pub fn save_as(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    replace(target, bytes, false, || true).map(|_| ())
}

/// 改名，`to` 已经有了就失败（AlreadyExists）。Linux 和 Windows 上是一步完成的：检查和改名之间
/// 别人建了同名的也不会被盖掉。内核太老、文件系统不支持时退回先看一眼再改，中间有很短的空当。
pub fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        const RENAME_NOREPLACE: libc::c_uint = 1;
        let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: 两个都是以 NUL 结尾的合法字符串，renameat2 只读它们
        let done = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                from_c.as_ptr(),
                libc::AT_FDCWD,
                to_c.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if done == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if !matches!(err.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL)) {
            return Err(err);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        let wide =
            |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
        let (from_w, to_w) = (wide(from), wide(to));
        // SAFETY: 两个都以 NUL 结尾；不带 MOVEFILE_REPLACE_EXISTING，目标已经有了就失败
        let ok = unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) };
        match ok {
            0 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
    #[cfg(not(windows))]
    {
        if fs::symlink_metadata(to).is_ok() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        fs::rename(from, to)
    }
}

/// 写好的临时文件 `temp`（在 `target` 旁边）换上去：权限（和 Linux 上的属主）照原来的。`target` 是
/// [`written_path`] 给的。
pub fn place_over(temp: &Path, target: &Path) -> std::io::Result<()> {
    if let Ok(meta) = fs::metadata(target) {
        keep_like(temp, &meta);
    }
    fs::rename(temp, target)
}

/// `temp` 的权限（和 Linux 上的属主）照原文件的。改不了就算了。
fn keep_like(temp: &Path, meta: &Metadata) {
    // 先换属主：换的时候系统会去掉 setuid 这类位
    #[cfg(unix)]
    keep_owner(temp, meta);
    let _ = fs::set_permissions(temp, meta.permissions());
}

/// 属主照原文件的（root 改别人的文件时，新文件不该变成 root 的）。改不了就算了。
#[cfg(unix)]
fn keep_owner(temp: &Path, meta: &Metadata) {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::MetadataExt as _;
    let Ok(path) = std::ffi::CString::new(temp.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: path 是以 NUL 结尾的合法字符串，chown 只读它
    unsafe {
        libc::chown(path.as_ptr(), meta.uid(), meta.gid());
    }
}

/// 建目录（路径上缺的一起建）；已经有了就失败。
pub fn make_dir(repo: &str, path: &str) -> Result<()> {
    make_dir_mode(repo, path, None)
}

/// 同 [`make_dir`]，`mode` 是要的权限位（Linux 映射里的程序建目录时给的，已去掉它的 umask）。
/// 建的时候就按它建，不先建宽了再改；主机进程的 umask 照样再去掉一些，只会更严。Windows 上不管。
pub fn make_dir_mode(repo: &str, path: &str, mode: Option<u32>) -> Result<()> {
    let full = resolve_inside(repo, path)?;
    if fs::symlink_metadata(&full).is_ok() {
        bail!("{}", tf!("{path} 已存在", path));
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(mode & 0o7777);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder
        .create(&full)
        .with_context(|| tf!("无法创建 {path}", path = full.display()))
}

/// 永久删除：目录连里面的一起删；符号链接只删链接本身。
pub fn remove(repo: &str, path: &str) -> Result<()> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法删除 {path}", path = full.display());
    let meta = fs::symlink_metadata(&full).with_context(failed)?;
    if meta.file_type().is_symlink() {
        // Windows 上指向目录的链接要按目录删
        return fs::remove_file(&full)
            .or_else(|_| fs::remove_dir(&full))
            .with_context(failed);
    }
    match meta.is_dir() {
        true => fs::remove_dir_all(&full),
        false => fs::remove_file(&full),
    }
    .with_context(failed)
}

/// 两个路径是不是同一个东西。链接不跟着走：指向 `b` 的链接 `a` 和 `b` 是两个。
#[cfg(unix)]
fn same_entry(a: &Path, b: &Path) -> bool {
    let id = |path: &Path| fs::symlink_metadata(path).ok().map(|meta| identity(&meta));
    id(a).is_some_and(|own| Some(own) == id(b))
}

/// Windows 上名字只差大小写的就是同一个，看它们走到底是不是一处就够了。
#[cfg(not(unix))]
fn same_entry(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// 改名（也可以挪到别的目录，缺的目录一起建）；`to` 已经有了就失败，不盖掉别的文件。
pub fn rename(repo: &str, from: &str, to: &str) -> Result<()> {
    let source = resolve_inside(repo, from)?;
    let target = resolve_inside(repo, to)?;
    let exists = || tf!("{path} 已存在", path = to);
    // 只改大小写、而且真是同一个文件（Windows 上不分大小写）：不算已存在。只看名字转成小写一样
    // 不够：Linux 上 readme.md 和 README.md 是两个文件，原来会把另一个盖掉
    let same =
        from.to_lowercase() == to.to_lowercase() && from != to && same_entry(&source, &target);
    if !same && fs::symlink_metadata(&target).is_ok() {
        bail!("{}", exists());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .with_context(|| tf!("无法创建 {path}", path = parent.display()))?;
    }
    let renamed = match same {
        true => fs::rename(&source, &target),
        false => rename_noreplace(&source, &target),
    };
    match renamed {
        Err(err) if err.kind() == ErrorKind::AlreadyExists => bail!("{}", exists()),
        renamed => renamed.with_context(|| tf!("无法重命名 {path}", path = from)),
    }
}

/// 把 `bytes` 写到文件的 `offset` 那里，文件不够长就接长；别的地方不动。`create` 为真时文件不在
/// 就新建，否则文件不在是出错。`id` 不是 0 时只写身份是它的那个文件（见 [`check_identity`]）。
/// 返回写完以后文件的情况。
pub fn write_at(
    repo: &str,
    path: &str,
    offset: u64,
    bytes: &[u8],
    create: bool,
    id: u64,
) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法写入 {path}", path = full.display());
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(create)
        .open(&full)
        .with_context(failed)?;
    check_identity(&file, &full, id).with_context(failed)?;
    if !bytes.is_empty() {
        file.seek(SeekFrom::Start(offset)).with_context(failed)?;
        file.write_all(bytes).with_context(failed)?;
    }
    stat_of_file(&file, &full).with_context(failed)
}

/// 把 `bytes` 接到文件末尾（按主机上这时候的末尾，`O_APPEND`）：别的程序同时也在往里追加时不会
/// 盖掉它们写的。`id` 同 [`write_at`]。返回写完以后文件的情况。
pub fn append(repo: &str, path: &str, bytes: &[u8], id: u64) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法写入 {path}", path = full.display());
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&full)
        .with_context(failed)?;
    check_identity(&file, &full, id).with_context(failed)?;
    file.write_all(bytes).with_context(failed)?;
    stat_of_file(&file, &full).with_context(failed)
}

/// 改权限位（`mode & 0o7777`）。Windows 上只有只读属性：属主没有写权限就设上，有就去掉；目录不动。
pub fn set_mode(repo: &str, path: &str, mode: u32) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法修改 {path} 的权限", path = full.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&full, fs::Permissions::from_mode(mode & 0o7777))
            .with_context(failed)?;
    }
    #[cfg(not(unix))]
    {
        let meta = fs::metadata(&full).with_context(failed)?;
        if !meta.is_dir() {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(mode & 0o200 == 0);
            fs::set_permissions(&full, permissions).with_context(failed)?;
        }
    }
    stat_at(&full)
}

/// 把文件截短或接长到 `size` 字节。`new` 为真是新建一个文件：已经有了就失败。
pub fn resize(repo: &str, path: &str, size: u64, new: bool) -> Result<FsStat> {
    resize_mode(repo, path, size, new, None, 0)
}

/// 同 [`resize`]，新建时按 `mode` 的权限位建（见 [`make_dir_mode`]）。`id` 同 [`write_at`]。
pub fn resize_mode(
    repo: &str,
    path: &str,
    size: u64,
    new: bool,
    mode: Option<u32>,
    id: u64,
) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法写入 {path}", path = full.display());
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(new);
    #[cfg(unix)]
    if let Some(mode) = mode.filter(|_| new) {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(mode & 0o7777);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let file = options
        .open(&full)
        // 系统给的错误留在后面：映射到本机的盘要按错误码分辨是「已存在」还是别的
        .map_err(|err| match err.kind() {
            ErrorKind::AlreadyExists => anyhow::Error::new(err).context(tf!("{path} 已存在", path)),
            _ => anyhow::Error::new(err).context(failed()),
        })?;
    check_identity(&file, &full, id).with_context(failed)?;
    file.set_len(size).with_context(failed)?;
    stat_of_file(&file, &full).with_context(failed)
}

/// 改修改时间（1970 年起的毫秒数）。
pub fn set_mtime(repo: &str, path: &str, mtime: u64) -> Result<FsStat> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法写入 {path}", path = full.display());
    let time = UNIX_EPOCH + std::time::Duration::from_millis(mtime);
    // 目录在 Windows 上要带着「备份」标志才打得开，这里只管文件；目录的时间改不了不算出错
    if full.is_dir() {
        return stat_at(&full);
    }
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&full)
        .with_context(failed)?;
    file.set_modified(time).with_context(failed)?;
    Ok(stat_of(&file.metadata().with_context(failed)?, &full))
}

/// 目录所在的盘一共多大、当前用户还能用多少。
#[cfg(unix)]
pub fn space(repo: &str) -> Result<FsSpace> {
    use std::os::unix::ffi::OsStrExt as _;
    let full = resolve(repo, "")?;
    let path = std::ffi::CString::new(full.as_os_str().as_bytes())?;
    // SAFETY：path 是以 NUL 结尾的合法字符串，info 是这里的一块内存，statvfs 往里填
    let info = unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut info) != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| tf!("无法读取 {path}", path = full.display()));
        }
        info
    };
    let block = info.f_frsize as u64;
    Ok(FsSpace {
        total: info.f_blocks as u64 * block,
        free: info.f_bavail as u64 * block,
    })
}

/// 目录所在的盘一共多大、当前用户还能用多少。
#[cfg(windows)]
pub fn space(repo: &str) -> Result<FsSpace> {
    use std::os::windows::ffi::OsStrExt as _;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            free: *mut u64,
            total: *mut u64,
            all_free: *mut u64,
        ) -> i32;
    }
    let full = resolve(repo, "")?;
    let wide: Vec<u16> = full.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY：wide 以 NUL 结尾，两个数是这里的变量，函数往里填；第四个可以不要
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| tf!("无法读取 {path}", path = full.display()));
    }
    Ok(FsSpace { total, free })
}

/// 同 [`rename`]，`to` 已经有文件时直接盖掉（一步完成，中间没有两个都不在的时候）。
///
/// `to` 是目录时照 Linux 的 rename 来（Linux 上的映射盘要）：目录盖空目录可以，不空的报
/// 「目录不是空的」，文件、目录互相盖不了。Linux 上系统本来就是这样，一步完成；Windows 上系统盖不了
/// 目录，空目录先删掉再改名。
///
/// `keep`：盖掉的是普通文件时，权限和属主照被盖掉的那个（同 [`replace`]）。Windows 上的程序存盘常常是
/// 先写一个临时文件、再改名盖过去（映射到本机的盘上就走到这里），不然脚本的可执行位就没了。Linux 上的
/// 程序自己管权限，照系统的改名来。
pub fn rename_over(repo: &str, from: &str, to: &str, keep: bool) -> Result<()> {
    let source = resolve_inside(repo, from)?;
    let target = resolve_inside(repo, to)?;
    #[cfg(any(windows, unix))]
    let existing = fs::symlink_metadata(&target).ok();
    #[cfg(windows)]
    if existing.as_ref().is_some_and(|meta| meta.is_dir()) && source != target {
        let failed = || tf!("无法重命名 {path}", path = from);
        // ERROR_ACCESS_DENIED：文件盖不了目录；ERROR_DIR_NOT_EMPTY：目录不是空的
        if !fs::symlink_metadata(&source).is_ok_and(|meta| meta.is_dir()) {
            return Err(std::io::Error::from_raw_os_error(5)).with_context(failed);
        }
        if fs::read_dir(&target).with_context(failed)?.next().is_some() {
            return Err(std::io::Error::from_raw_os_error(145)).with_context(failed);
        }
        fs::remove_dir(&target).with_context(failed)?;
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .with_context(|| tf!("无法创建 {path}", path = parent.display()))?;
    }
    #[cfg(unix)]
    if let Some(meta) = existing.filter(|meta| keep && meta.is_file())
        && source != target
        && fs::symlink_metadata(&source).is_ok_and(|own| own.is_file())
    {
        let _ = fs::set_permissions(&source, meta.permissions());
        keep_owner(&source, &meta);
    }
    #[cfg(not(unix))]
    let _ = keep;
    fs::rename(&source, &target).with_context(|| tf!("无法重命名 {path}", path = from))
}

/// 只删这一种：`dir` 为真只删空目录，为假只删文件。Linux 上的映射盘删之前看过是哪一种，
/// 交给 [`remove_shallow`] 的话，看过以后主机上同名的换成了另一种（文件换成了空目录）也会删掉。
/// 是另一种时报系统的错（`unlink` 一个目录是 EISDIR，`rmdir` 一个文件是 ENOTDIR）。
pub fn remove_kind(repo: &str, path: &str, dir: bool) -> Result<()> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法删除 {path}", path = full.display());
    match dir {
        true => fs::remove_dir(&full),
        false => fs::remove_file(&full),
    }
    .with_context(failed)
}

/// 只删文件和空目录：目录里有东西就失败（映射到本机的盘上，删目录是系统自己一层层来的）。
pub fn remove_shallow(repo: &str, path: &str) -> Result<()> {
    let full = resolve_inside(repo, path)?;
    let failed = || tf!("无法删除 {path}", path = full.display());
    let meta = fs::symlink_metadata(&full).with_context(failed)?;
    match meta.is_dir() {
        true => fs::remove_dir(&full),
        // Windows 上指向目录的链接要按目录删
        false => fs::remove_file(&full).or_else(|_| fs::remove_dir(&full)),
    }
    .with_context(failed)
}

/// 找子仓库时往下最多走几层（仓库根下面的目录是第 1 层）。
const REPOS_MAX_DEPTH: usize = 6;
/// 找子仓库时最多看这么多个目录：再多就不找了，结果标成没找全。
const REPOS_MAX_DIRS: usize = 40_000;
/// 最多报这么多个子仓库。
const REPOS_MAX_FOUND: usize = 500;

/// 仓库目录里面还有哪些仓库（下面有 `.git` 的目录：单独克隆进来的、子模块都算），给的是相对
/// 仓库根的路径，按名字排。一个项目的各个插件各是一个仓库时（NocoBase 的业务插件），在一个
/// 标签页里看它们用。
///
/// 以 `.` 开头的目录和 `node_modules` 不进去；符号链接、目录联接不跟（会绕出去、绕回来）；
/// 找到的仓库不再往里找。层数、目录数有上限，到了上限 `truncated` 为真。
pub fn find_repos(repo: &str) -> Result<SubRepos> {
    let root = resolve(repo, "")?;
    fs::read_dir(&root).with_context(|| tf!("无法读取 {path}", path = root.display()))?;
    let mut found = SubRepos::default();
    // 一层层往下：近的先找到，到了上限丢掉的是深处的
    let mut level: Vec<(PathBuf, String)> = vec![(root, String::new())];
    let mut seen = 0;
    for _ in 0..REPOS_MAX_DEPTH {
        let mut next = Vec::new();
        for (dir, relative) in level {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || name == "node_modules" {
                    continue;
                }
                seen += 1;
                if seen > REPOS_MAX_DIRS || found.repos.len() >= REPOS_MAX_FOUND {
                    found.truncated = true;
                    found.repos.sort_by_cached_key(|path| path.to_lowercase());
                    found
                        .worktrees
                        .sort_by_cached_key(|path| path.to_lowercase());
                    return Ok(found);
                }
                let path = entry.path();
                let relative = match relative.is_empty() {
                    true => name,
                    false => format!("{relative}/{name}"),
                };
                // 子模块、工作树的 `.git` 是一个文件
                if fs::symlink_metadata(path.join(".git")).is_ok() {
                    if linked_worktree(&path) {
                        found.worktrees.push(relative.clone());
                    }
                    found.repos.push(relative);
                } else {
                    next.push((path, relative));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    found.repos.sort_by_cached_key(|path| path.to_lowercase());
    found
        .worktrees
        .sort_by_cached_key(|path| path.to_lowercase());
    Ok(found)
}

/// 不是仓库的目录列文件时往下最多走几层、最多看几个目录、最多列几个文件。
const WALK_MAX_DEPTH: usize = 8;
const WALK_MAX_DIRS: usize = 5_000;
const WALK_MAX_FILES: usize = 20_000;

/// 不是仓库的目录里的文件（按名称过滤用），写法同 `git ls-files`：相对 `dir`、用 `/` 分隔，里面的
/// 仓库只列一项目录（末尾带 `/`）。`.git`、`node_modules` 不进去，指向目录的链接不跟；近的先列，到了
/// 上限不再列。
pub fn walk_files(dir: &str) -> Result<Vec<String>> {
    let root = resolve(dir, "")?;
    fs::read_dir(&root).with_context(|| tf!("无法读取 {path}", path = root.display()))?;
    let mut found = Vec::new();
    let mut level: Vec<(PathBuf, String)> = vec![(root, String::new())];
    let mut seen = 0;
    'walk: for _ in 0..WALK_MAX_DEPTH {
        let mut next = Vec::new();
        for (dir, relative) in level {
            seen += 1;
            if seen > WALK_MAX_DIRS {
                break 'walk;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if found.len() >= WALK_MAX_FILES {
                    break 'walk;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let (path, name) = (entry.path(), entry.file_name());
                let name = name.to_string_lossy();
                let relative = match relative.is_empty() {
                    true => name.to_string(),
                    false => format!("{relative}/{name}"),
                };
                if kind.is_dir() {
                    match name.as_ref() {
                        ".git" | "node_modules" => {}
                        _ if fs::symlink_metadata(path.join(".git")).is_ok() => {
                            found.push(format!("{relative}/"))
                        }
                        _ => next.push((path, relative)),
                    }
                } else if kind.is_file() || path.is_file() {
                    found.push(relative);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    found.sort_unstable();
    Ok(found)
}

/// `dir` 是工作树（`git worktree add` 建的）：`.git` 是文件，指向的目录里有 `commondir`（子模块的没有）。
pub fn linked_worktree(dir: &Path) -> bool {
    let Ok(text) = fs::read_to_string(dir.join(".git")) else {
        return false;
    };
    let Some(gitdir) = text.trim().strip_prefix("gitdir:") else {
        return false;
    };
    dir.join(gitdir.trim()).join("commondir").is_file()
}

/// `dir` 在一个工作树里（`git worktree add` 建的）：工作树的根。在主仓库、子模块里，不在仓库里是 None。
pub fn worktree_root(dir: &Path) -> Option<&Path> {
    dir.ancestors()
        .find(|dir| dir.join(".git").exists())
        .filter(|root| linked_worktree(root))
}

/// Linux（和别的 Unix）：把 `full` 移到回收站。先交给 `gio trash`（照 freedesktop 的回收站规范，
/// 别的盘上的放那块盘自己的 `.Trash-<uid>`，文件管理器里能还原）；没有 gio、gio 也放不了时自己移进
/// `~/.local/share/Trash`（[`home_trash`]，只能是同一块盘上的）。都不行就报错，不改成直接删：确认框
/// 说的是移到回收站。
#[cfg(unix)]
pub fn move_to_trash(full: &Path) -> Result<()> {
    let gio = std::process::Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(full)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output();
    let said = match gio {
        Ok(out) if out.status.success() => return Ok(()),
        Ok(out) => Some(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(_) => None,
    };
    home_trash(full).map_err(|err| match said {
        Some(text) if !text.is_empty() => anyhow::anyhow!("{text}"),
        _ => err,
    })
}

/// 照 freedesktop 的回收站规范移进 `$XDG_DATA_HOME/Trash`（没设就是 `~/.local/share/Trash`）：
/// `files/` 里放东西，`info/` 里同名加 `.trashinfo` 记原来在哪、什么时候删的。重名的后面加 ` 2`、
/// ` 3`（先独占地建 info 占住名字）。跨盘移不了（EXDEV）就报错。
#[cfg(unix)]
fn home_trash(full: &Path) -> Result<()> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let data = env("XDG_DATA_HOME")
        .or_else(|| env("HOME").map(|home| home.join(".local").join("share")))
        .context(tr("找不到回收站"))?;
    trash_into(&data.join("Trash"), full)
}

/// [`home_trash`] 移进回收站目录 `trash`。
#[cfg(unix)]
fn trash_into(trash: &Path, full: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::DirBuilderExt as _;
    let (files, info) = (trash.join("files"), trash.join("info"));
    for dir in [&files, &info] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let absolute = match full.is_absolute() {
        true => full.to_path_buf(),
        false => std::env::current_dir()?.join(full),
    };
    let name = absolute
        .file_name()
        .context(tr("找不到回收站"))?
        .to_string_lossy()
        .into_owned();
    let mut encoded = String::new();
    for &byte in absolute.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    let record = format!(
        "[Trash Info]\nPath={encoded}\nDeletionDate={}\n",
        local_time_now()
    );
    for n in 1u32.. {
        let taken = match n {
            1 => name.clone(),
            n => format!("{name} {n}"),
        };
        let note = info.join(format!("{taken}.trashinfo"));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&note)
        {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        };
        file.write_all(record.as_bytes())?;
        drop(file);
        return match fs::rename(&absolute, files.join(&taken)) {
            Ok(()) => Ok(()),
            Err(err) => {
                let _ = fs::remove_file(&note);
                Err(err.into())
            }
        };
    }
    unreachable!()
}

/// 现在的本地时间，回收站记录的写法：`2026-11-24T15:04:05`。
#[cfg(unix)]
// musl 版的 libc 把 time_t 标成了过时的（以后要换成 64 位），这里只是照着系统的定义传给 localtime_r
#[allow(deprecated)]
pub fn local_time_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs()) as libc::time_t;
    // SAFETY: localtime_r 只写给它的 tm
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// 同上。
#[cfg(windows)]
pub fn local_time_now() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime 只写给它的 st
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// 照这台主机的时区，本地时间 `local`（从 1970-01-01 00:00 起的秒）是哪一刻（从 1970 年起的秒）。没有时区的
/// 本地时间（zip 里写的）换算用。
#[cfg(unix)]
// musl 版的 libc 把 time_t 标成了过时的，见 `local_time_now`
#[allow(deprecated)]
pub fn local_to_epoch(local: i64) -> i64 {
    let wall = crate::schedule::Wall::from_minutes(local.div_euclid(60));
    // SAFETY: mktime 只读写给它的 tm
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = wall.year - 1900;
    tm.tm_mon = wall.month as i32 - 1;
    tm.tm_mday = wall.day as i32;
    tm.tm_hour = wall.hour as i32;
    tm.tm_min = wall.minute as i32;
    tm.tm_sec = local.rem_euclid(60) as i32;
    // 是不是夏令时由它照时区定
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as i64 }
}

/// 照这台主机的时区，本地时间 `local`（从 1970-01-01 00:00 起的秒）是哪一刻（从 1970 年起的秒）。没有时区的
/// 本地时间（zip 里写的）换算用。
#[cfg(windows)]
pub fn local_to_epoch(local: i64) -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::TzSpecificLocalTimeToSystemTimeEx;
    let wall = crate::schedule::Wall::from_minutes(local.div_euclid(60));
    let from = SYSTEMTIME {
        wYear: wall.year as u16,
        wMonth: wall.month as u16,
        wDayOfWeek: 0,
        wDay: wall.day as u16,
        wHour: wall.hour as u16,
        wMinute: wall.minute as u16,
        wSecond: local.rem_euclid(60) as u16,
        wMilliseconds: 0,
    };
    // SAFETY: 只写给它的 SYSTEMTIME；时区给空的是现在用的，夏令时照那一年的
    let mut to: SYSTEMTIME = unsafe { std::mem::zeroed() };
    if unsafe { TzSpecificLocalTimeToSystemTimeEx(std::ptr::null(), &from, &mut to) } == 0 {
        return local;
    }
    let wall = crate::schedule::Wall::new(
        i32::from(to.wYear),
        u32::from(to.wMonth),
        u32::from(to.wDay),
        u32::from(to.wHour),
        u32::from(to.wMinute),
    );
    wall.minutes() * 60 + i64::from(to.wSecond)
}

/// 字节数写成人看的大小：`812 B`、`3.4 KB`、`12 MB`、`340 KB`。不到 100 的留一位小数
/// （是 0 就不写），100 以上取整。界面上所有的大小都用它（kuaid 写的提示也是），写法一致。
pub fn human_size(bytes: u64) -> String {
    let unit = size_unit(bytes);
    format!("{} {}", size_in(bytes, unit), SIZE_UNITS[unit])
}

/// 用了多少、一共多少，都用总量的单位，只写一次：`19.2 / 32 GB`。地方窄时用。
pub fn size_pair(used: u64, total: u64) -> String {
    let unit = size_unit(total);
    format!("{} / {}", size_in(used, unit), human_size(total))
}

const SIZE_UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// `bytes` 用第几级单位写。取整以后是 1024 的（1023.5 起）写成下一级的 1。
fn size_unit(bytes: u64) -> usize {
    if bytes < 1024 {
        return 0;
    }
    let (mut value, mut unit) = (bytes as f64 / 1024., 1);
    while value >= 1023.5 && unit < SIZE_UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    unit
}

/// `bytes` 用第 `unit` 级单位写的数：不到 100 的留一位小数（是 0 就不写），100 以上取整。
fn size_in(bytes: u64, unit: usize) -> String {
    let value = bytes as f64 / 1024_f64.powi(unit as i32);
    if value >= 100. {
        return format!("{value:.0}");
    }
    let text = format!("{value:.1}");
    match text.strip_suffix(".0") {
        Some(whole) => whole.to_string(),
        None => text,
    }
}

#[cfg(test)]
mod size_tests {
    use super::{human_size, size_pair};

    #[test]
    fn 用量只写一次单位() {
        let gb = 1 << 30;
        assert_eq!(size_pair(19 * gb + gb / 5, 32 * gb), "19.2 / 32 GB");
        assert_eq!(size_pair(gb / 2, 8 * gb), "0.5 / 8 GB");
        assert_eq!(size_pair(476 * gb, 931 * gb), "476 / 931 GB");
        assert_eq!(size_pair(0, 512), "0 / 512 B");
    }

    #[test]
    fn 大小写成人看的() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1 KB");
        assert_eq!(human_size(3482), "3.4 KB");
        assert_eq!(human_size(340 * 1024), "340 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 300 * 1024), "5.3 MB");
        assert_eq!(human_size(12 << 20), "12 MB");
        assert_eq!(human_size(20 << 20), "20 MB");
        assert_eq!(human_size((18 << 20) + (410 << 10)), "18.4 MB");
        assert_eq!(human_size(3 << 30), "3 GB");
        // 差一点到 1 MB 的不写成 1024 KB
        assert_eq!(human_size((1 << 20) - 1), "1 MB");
    }
}

#[cfg(test)]
mod git_name_tests {
    use super::is_git_name;

    #[test]
    fn 认得出各种写法的git目录() {
        for name in [
            ".git", ".GIT", ".Git", ".git.", ".git ", ".git. .", "GIT~1", "git~1",
        ] {
            assert!(is_git_name(name), "{name:?}");
        }
        for name in [
            "git",
            ".gitignore",
            ".github",
            "a.git",
            ".git~1",
            "GIT~2",
            "..git",
        ] {
            assert!(!is_git_name(name), "{name:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 本地时间换成哪一刻_差的是时区() {
        // 2020-05-06 07:08:09、2024-02-29 23:59:59
        for local in [1_588_748_889, 1_709_251_199] {
            let offset = local - local_to_epoch(local);
            assert!(offset % 900 == 0 && offset.abs() <= 14 * 3600, "{offset}");
        }
    }
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn 另存盖掉已有文件_不留临时文件_目录不在时不建() {
        let repo = TempRepo::new();
        let target = repo.0.join("a.patch");
        fs::write(&target, b"old").unwrap();
        save_as(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        let left: Vec<_> = (fs::read_dir(&repo.0).unwrap().flatten())
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().contains(".kuai-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(save_as(&repo.0.join("none/b.patch"), b"x").is_err());
        assert!(!repo.0.join("none").exists());
    }

    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new() -> TempRepo {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "fr-files-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join(".git")).unwrap();
            TempRepo(dir)
        }

        fn repo(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn write(&self, path: &str, bytes: &[u8]) -> FsWritten {
            let params = FsWrite {
                repo: self.repo().into(),
                path: path.into(),
                ..Default::default()
            };
            write(&params, bytes).unwrap()
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn 路径换成了别的文件_按旧身份写入和截断都拒绝() {
        let repo = TempRepo::new();
        let root = repo.repo();
        let id = write_at(root, "a.bin", 0, b"old", true, 0).unwrap().id;
        assert_ne!(id, 0);
        // 同一个文件：照写，身份不变
        assert_eq!(write_at(root, "a.bin", 3, b"!", false, id).unwrap().id, id);
        assert_eq!(append(root, "a.bin", b"?", id).unwrap().id, id);
        // 主机上别的程序写个新文件改名盖掉它（编辑器保存、git 检出都这样）
        fs::write(repo.0.join("a.tmp"), b"new").unwrap();
        fs::rename(repo.0.join("a.tmp"), repo.0.join("a.bin")).unwrap();
        let stale = |result: Result<FsStat>| {
            let message = format!("{:#}", result.unwrap_err());
            #[cfg(unix)]
            let code = libc::ESTALE;
            #[cfg(windows)]
            let code = 1006;
            assert!(message.contains(&format!("(os error {code})")), "{message}");
        };
        stale(write_at(root, "a.bin", 0, b"X", false, id));
        stale(append(root, "a.bin", b"X", id));
        stale(resize_mode(root, "a.bin", 0, false, None, id));
        assert_eq!(fs::read(repo.0.join("a.bin")).unwrap(), b"new");
        // 不给身份的照旧写
        assert_ne!(write_at(root, "a.bin", 3, b"!", false, 0).unwrap().id, id);
    }

    #[test]
    fn 按偏移写_截断_改时间() {
        let repo = TempRepo::new();
        let root = repo.repo();
        // 文件不在：不让新建时出错，让新建时建出来
        assert!(write_at(root, "a.bin", 0, b"x", false, 0).is_err());
        assert_eq!(
            write_at(root, "a.bin", 0, b"hello", true, 0).unwrap().size,
            5
        );
        // 写中间：别的地方不动；写到末尾以后：中间补零
        assert_eq!(write_at(root, "a.bin", 1, b"EL", false, 0).unwrap().size, 5);
        assert_eq!(fs::read(repo.0.join("a.bin")).unwrap(), b"hELlo");
        assert_eq!(write_at(root, "a.bin", 7, b"!", false, 0).unwrap().size, 8);
        assert_eq!(fs::read(repo.0.join("a.bin")).unwrap(), b"hELlo\0\0!");
        // 空的一块：只是把文件建出来
        assert_eq!(write_at(root, "empty", 0, b"", true, 0).unwrap().size, 0);
        // 截短、接长；新建时已经有了就失败
        assert_eq!(resize(root, "a.bin", 2, false).unwrap().size, 2);
        assert_eq!(fs::read(repo.0.join("a.bin")).unwrap(), b"hE");
        assert_eq!(resize(root, "a.bin", 4, false).unwrap().size, 4);
        assert_eq!(fs::read(repo.0.join("a.bin")).unwrap(), b"hE\0\0");
        assert!(resize(root, "a.bin", 0, true).is_err());
        assert_eq!(resize(root, "new.bin", 0, true).unwrap().size, 0);
        assert!(resize(root, "nope.bin", 3, false).is_err());
        // 改修改时间；目录的不改也不出错
        let then = 1_700_000_000_000;
        assert_eq!(set_mtime(root, "a.bin", then).unwrap().mtime, then);
        assert_eq!(stat(root, "a.bin").unwrap().mtime, then);
        fs::create_dir(repo.0.join("d")).unwrap();
        assert!(set_mtime(root, "d", then).unwrap().dir);
        // 不能动仓库根
        assert!(write_at(root, "", 0, b"x", true, 0).is_err());
    }

    /// 映射盘（Linux 上的 FUSE）要的那几样。
    #[test]
    fn 目录盖空目录_追加_改权限_按种类删() {
        let repo = TempRepo::new();
        let root = repo.repo();
        let os_code = |err: &anyhow::Error| {
            err.chain()
                .find_map(|cause| cause.downcast_ref::<std::io::Error>())
                .and_then(std::io::Error::raw_os_error)
        };
        // 目录盖空目录可以；不空的不行，报「目录不是空的」（映射盘上换成 ENOTEMPTY）
        fs::create_dir_all(repo.0.join("src/inner")).unwrap();
        fs::create_dir(repo.0.join("empty")).unwrap();
        rename_over(root, "src", "empty", true).unwrap();
        assert!(repo.0.join("empty/inner").is_dir());
        assert!(!repo.0.join("src").exists());
        fs::create_dir(repo.0.join("other")).unwrap();
        let err = rename_over(root, "other", "empty", true).unwrap_err();
        #[cfg(unix)]
        assert_eq!(os_code(&err), Some(libc::ENOTEMPTY));
        #[cfg(windows)]
        assert_eq!(os_code(&err), Some(145));
        // 文件盖不了目录
        fs::write(repo.0.join("f.txt"), b"x").unwrap();
        assert!(rename_over(root, "f.txt", "other", true).is_err());
        assert!(repo.0.join("f.txt").is_file() && repo.0.join("other").is_dir());
        // 追加：接在主机上这时候的末尾
        fs::write(repo.0.join("log"), b"12345").unwrap();
        assert_eq!(append(root, "log", b"abc", 0).unwrap().size, 8);
        assert_eq!(fs::read(repo.0.join("log")).unwrap(), b"12345abc");
        assert!(append(root, "nope", b"x", 0).is_err());
        // 权限位：Linux 上照给的改，列目录、查属性都带着；Windows 上只有只读属性
        #[cfg(unix)]
        {
            assert_eq!(set_mode(root, "f.txt", 0o755).unwrap().mode, 0o755);
            assert_eq!(stat(root, "f.txt").unwrap().mode, 0o755);
            let listed = list(root, "").unwrap();
            let entry = listed.iter().find(|entry| entry.name == "f.txt").unwrap();
            assert_eq!(entry.mode, 0o755);
        }
        #[cfg(windows)]
        {
            assert!(set_mode(root, "f.txt", 0o444).unwrap().readonly);
            assert!(!set_mode(root, "f.txt", 0o644).unwrap().readonly);
            assert_eq!(stat(root, "f.txt").unwrap().mode, 0);
        }
        // 按种类删：说是文件的不删目录，说是目录的不删文件
        assert!(remove_kind(root, "other", false).is_err());
        assert!(repo.0.join("other").is_dir());
        assert!(remove_kind(root, "f.txt", true).is_err());
        assert!(repo.0.join("f.txt").is_file());
        remove_kind(root, "other", true).unwrap();
        remove_kind(root, "f.txt", false).unwrap();
        assert!(!repo.0.join("other").exists() && !repo.0.join("f.txt").exists());
    }

    #[test]
    fn 盘的大小_盖掉已有的_只删空目录() {
        let repo = TempRepo::new();
        let root = repo.repo();
        let disk = space(root).unwrap();
        assert!(disk.total > 0 && disk.free <= disk.total);
        // 列目录带上 .git
        let names = |all: bool| -> Vec<String> {
            let mut names: Vec<String> = list_with(root, "", all)
                .unwrap()
                .into_iter()
                .map(|entry| entry.name)
                .collect();
            names.sort();
            names
        };
        fs::write(repo.0.join("a.txt"), b"a").unwrap();
        fs::write(repo.0.join("b.txt"), b"b").unwrap();
        assert_eq!(names(false), ["a.txt", "b.txt"]);
        assert_eq!(names(true), [".git", "a.txt", "b.txt"]);
        // 改名盖掉已有的文件；目标是目录就不盖
        assert!(rename(root, "a.txt", "b.txt").is_err());
        rename_over(root, "a.txt", "b.txt", true).unwrap();
        assert_eq!(fs::read(repo.0.join("b.txt")).unwrap(), b"a");
        assert!(!repo.0.join("a.txt").exists());
        fs::create_dir_all(repo.0.join("d/sub")).unwrap();
        assert!(rename_over(root, "b.txt", "d", true).is_err());
        // 只删空目录和文件
        assert!(remove_shallow(root, "d").is_err());
        remove_shallow(root, "d/sub").unwrap();
        remove_shallow(root, "d").unwrap();
        remove_shallow(root, "b.txt").unwrap();
        assert_eq!(names(false), Vec::<String>::new());
        assert!(remove_shallow(root, "nope").is_err());
    }

    #[test]
    fn 路径只能在仓库里() {
        let root = if cfg!(windows) { r"C:\r" } else { "/r" };
        assert_eq!(resolve(root, "").unwrap(), PathBuf::from(root));
        assert_eq!(
            resolve(root, "a/b c/中文.txt").unwrap(),
            Path::new(root).join("a").join("b c").join("中文.txt")
        );
        // 多出来的斜杠不算错
        assert_eq!(
            resolve(root, "/a//b/").unwrap(),
            Path::new(root).join("a").join("b")
        );
        for bad in ["..", "a/../b", "./a", "a/."] {
            assert!(resolve(root, bad).is_err(), "{bad}");
        }
        #[cfg(windows)]
        for bad in [r"a\..\b", r"C:\x", "C:", r"\\server\share"] {
            assert!(resolve(root, bad).is_err(), "{bad}");
        }
        assert!(resolve("", "a").is_err());
        // 列目录时换成了 U+FFFD 的名字：对不上真的文件，不操作
        assert!(resolve(root, "a/\u{FFFD}.txt").is_err());
        // 仓库根本身不能读写、删除
        assert!(read(root, "", 0, 10, None).is_err());
        assert!(remove(root, "/").is_err());
    }

    #[test]
    fn 找子仓库_不进点目录和_node_modules_找到的不再往里找() {
        let temp = TempRepo::new();
        let make = |path: &str| fs::create_dir_all(temp.0.join(path)).unwrap();
        make("packages/plugins/@org/plugin-b/.git");
        make("packages/plugins/@org/Plugin-a/.git");
        // 仓库里面的仓库不报：要看就进那个仓库看
        make("packages/plugins/@org/Plugin-a/vendor/inner/.git");
        make("packages/core/src");
        make("node_modules/dep/.git");
        make(".cache/x/.git");
        // 子模块：.git 是一个文件
        make("libs/sub");
        fs::write(
            temp.0.join("libs/sub/.git"),
            "gitdir: ../../.git/modules/sub",
        )
        .unwrap();
        // 工作树：.git 是文件，指向的目录里有 commondir（绝对、相对路径都认）
        make(".git/worktrees/wt");
        fs::write(temp.0.join(".git/worktrees/wt/commondir"), "../..").unwrap();
        make("trees/wt");
        let gitdir = temp.0.join(".git/worktrees/wt");
        fs::write(
            temp.0.join("trees/wt/.git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        make("trees/rel");
        fs::write(
            temp.0.join("trees/rel/.git"),
            "gitdir: ../../.git/worktrees/wt",
        )
        .unwrap();
        make("trees/wt/src/a");
        let root = |dir: &str| worktree_root(&temp.0.join(dir)).map(Path::to_path_buf);
        assert_eq!(root("trees/wt/src/a"), Some(temp.0.join("trees/wt")));
        assert_eq!(root("trees/rel"), Some(temp.0.join("trees/rel")));
        assert_eq!((root("libs/sub"), root("packages/core/src")), (None, None));
        // 太深的不找
        make("a/b/c/d/e/f/deep/.git");
        make("a/b/c/d/e/ok/.git");

        let found = find_repos(temp.repo()).unwrap();
        assert_eq!(
            found.repos,
            [
                "a/b/c/d/e/ok",
                "libs/sub",
                "packages/plugins/@org/Plugin-a",
                "packages/plugins/@org/plugin-b",
                "trees/rel",
                "trees/wt",
            ]
        );
        assert_eq!(found.worktrees, ["trees/rel", "trees/wt"]);
        assert!(!found.truncated);
        assert!(find_repos(temp.0.join("nope").to_str().unwrap()).is_err());
    }

    #[test]
    fn 不是仓库的目录列文件_不进_git_和_node_modules_里面的仓库只列一项() {
        let temp = TempRepo::new();
        let put = |path: &str| {
            let full = temp.0.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, "x").unwrap();
        };
        for path in [
            "a.txt",
            "docs/b.md",
            "docs/deep/c.md",
            ".hidden/d",
            ".git/config",
            "node_modules/x/index.js",
            "inner/.git/HEAD",
            "inner/src/e.rs",
        ] {
            put(path);
        }
        assert_eq!(
            walk_files(temp.repo()).unwrap(),
            [
                ".hidden/d",
                "a.txt",
                "docs/b.md",
                "docs/deep/c.md",
                "inner/"
            ]
        );
        assert!(walk_files(temp.0.join("nope").to_str().unwrap()).is_err());
    }

    #[test]
    fn 列目录_读_写_改名_删除() {
        let temp = TempRepo::new();
        let repo = temp.repo();
        // 新建：路径上缺的目录一起建
        let created = FsWrite {
            repo: repo.into(),
            path: "src/子 目录/a.txt".into(),
            create: true,
            ..Default::default()
        };
        let written = write(&created, b"hello\r\n\xd6\xd0").unwrap();
        assert!(!written.conflict && written.stat.exists && written.stat.size == 9);
        // 已经有了：新建失败
        assert!(write(&created, b"x").is_err());
        make_dir(repo, "docs").unwrap();
        assert!(make_dir(repo, "docs").is_err());

        // 列出来有文件有目录，没有 .git
        let mut root = list(repo, "").unwrap();
        root.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = root.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        assert_eq!(names, [("docs", true), ("src", true)]);
        let inner = list(repo, "src/子 目录").unwrap();
        assert_eq!(inner.len(), 1);
        assert_eq!(
            (inner[0].name.as_str(), inner[0].dir, inner[0].size),
            ("a.txt", false, 9)
        );
        assert!(inner[0].mtime > 0);

        // 按原样读，可以只读一段
        let (whole, bytes) = read(repo, "src/子 目录/a.txt", 0, READ_MAX, None).unwrap();
        assert_eq!(bytes, b"hello\r\n\xd6\xd0");
        assert_eq!(whole.size, 9);
        let (_, part) = read(repo, "src/子 目录/a.txt", 2, 3, None).unwrap();
        assert_eq!(part, b"llo");
        let (_, end) = read(repo, "src/子 目录/a.txt", 9, 3, None).unwrap();
        assert!(end.is_empty());
        assert!(read(repo, "src", 0, 10, None).is_err());
        // 比 whole 大的不读，只回大小
        let (info, none) = read(repo, "src/子 目录/a.txt", 0, READ_MAX, Some(8)).unwrap();
        assert_eq!((info.size, none.len()), (9, 0));
        let (_, all) = read(repo, "src/子 目录/a.txt", 0, READ_MAX, Some(9)).unwrap();
        assert_eq!(all.len(), 9);

        // 改名：不盖掉别的文件
        temp.write("b.txt", b"b");
        assert!(rename(repo, "src/子 目录/a.txt", "b.txt").is_err());
        rename(repo, "src/子 目录/a.txt", "moved/c.txt").unwrap();
        assert!(!stat_at(&temp.0.join("src/子 目录/a.txt")).unwrap().exists);
        assert_eq!(
            fs::read(temp.0.join("moved/c.txt")).unwrap(),
            b"hello\r\n\xd6\xd0"
        );

        // 删除：目录连里面的一起
        remove(repo, "moved").unwrap();
        remove(repo, "b.txt").unwrap();
        assert!(remove(repo, "b.txt").is_err());
        assert!(!stat(repo, "moved").unwrap().exists);
    }

    #[test]
    fn 刷盘返回现在的情况() {
        let temp = TempRepo::new();
        temp.write("a.txt", b"hello");
        let stat = sync(temp.repo(), "a.txt").unwrap();
        assert_eq!((stat.exists, stat.size), (true, 5));
        // 不在的文件、仓库根都不行，也不会新建
        assert!(sync(temp.repo(), "missing.txt").is_err());
        assert!(!temp.0.join("missing.txt").exists());
        assert!(sync(temp.repo(), "").is_err());
    }

    #[test]
    fn 保存时别人改过就不写() {
        let temp = TempRepo::new();
        let opened = temp.write("a.txt", b"one").stat;
        let save = |expect: Option<FsExpect>, bytes: &[u8]| {
            let params = FsWrite {
                repo: temp.repo().into(),
                path: "a.txt".into(),
                create: false,
                expect,
            };
            write(&params, bytes).unwrap()
        };
        // 没人动过：写进去
        let saved = save(Some(opened.into()), b"two!");
        assert!(!saved.conflict);
        assert_eq!(saved.stat.size, 4);
        // 拿旧的情况再存：大小对不上，不写
        let stale = save(Some(opened.into()), b"three");
        assert!(stale.conflict);
        assert_eq!(stale.stat.size, 4);
        assert_eq!(fs::read(temp.0.join("a.txt")).unwrap(), b"two!");
        // 不管冲突：直接换掉
        assert!(!save(None, b"three").conflict);
        assert_eq!(fs::read(temp.0.join("a.txt")).unwrap(), b"three");
        // 文件被删了也算冲突
        fs::remove_file(temp.0.join("a.txt")).unwrap();
        let gone = save(Some(saved.stat.into()), b"x");
        assert!(gone.conflict && !gone.stat.exists);
        // 没留下临时文件
        assert!(list(temp.repo(), "").unwrap().is_empty());
    }

    /// 改得一样长、修改时间又放了回去（有的生成器、解压、同步工具这样）：只有内容看得出来。
    #[test]
    fn 保存时别人改得一样长_修改时间也一样_照样不写() {
        let temp = TempRepo::new();
        temp.write("a.txt", b"one");
        let (opened, bytes) = read(temp.repo(), "a.txt", 0, READ_MAX, None).unwrap();
        assert_eq!(
            (bytes.as_slice(), opened.sum),
            (&b"one"[..], sum_of(b"one"))
        );
        fs::write(temp.0.join("a.txt"), "two").unwrap();
        set_mtime(temp.repo(), "a.txt", opened.mtime).unwrap();
        let now = stat(temp.repo(), "a.txt").unwrap();
        assert_eq!((now.mtime, now.size), (opened.mtime, opened.size));
        let save = |expect: FsExpect| {
            let params = FsWrite {
                repo: temp.repo().into(),
                path: "a.txt".into(),
                create: false,
                expect: Some(expect),
            };
            write(&params, b"mine").unwrap()
        };
        assert!(save(opened.into()).conflict);
        assert_eq!(fs::read(temp.0.join("a.txt")).unwrap(), b"two");
        // 存成的那份也带着，接着存还比得出来
        let (fresh, _) = read(temp.repo(), "a.txt", 0, READ_MAX, None).unwrap();
        let saved = save(fresh.into());
        assert!(!saved.conflict);
        assert_eq!(saved.stat.sum, sum_of(b"mine"));
        // 只读了一段的不算
        let (part, _) = read(temp.repo(), "a.txt", 0, 2, None).unwrap();
        assert_eq!(part.sum, 0);
    }

    #[test]
    fn 改名不盖掉别的文件_只改大小写照样能改() {
        let temp = TempRepo::new();
        let root = temp.repo();
        let path = |name: &str| temp.0.join(name);
        // 一步完成的不覆盖改名
        fs::write(path("a"), "a").unwrap();
        fs::write(path("b"), "b").unwrap();
        let err = rename_noreplace(&path("a"), &path("b")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path("b")).unwrap(), b"b");
        rename_noreplace(&path("a"), &path("c")).unwrap();
        assert_eq!(fs::read(path("c")).unwrap(), b"a");
        // 只改大小写
        temp.write("readme.md", b"x");
        rename(root, "readme.md", "README.md").unwrap();
        let names: Vec<String> = list(root, "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"README.md".to_string()), "{names:?}");
        // Linux 上大小写不同是两个文件：不能把另一个盖掉
        #[cfg(unix)]
        {
            temp.write("x.md", b"lower");
            temp.write("X.md", b"upper");
            assert!(rename(root, "x.md", "X.md").is_err());
            assert_eq!(fs::read(path("X.md")).unwrap(), b"upper");
            assert_eq!(fs::read(path("x.md")).unwrap(), b"lower");
            // 指向它的链接也是另一个
            std::os::unix::fs::symlink("Y.md", path("y.md")).unwrap();
            temp.write("Y.md", b"real");
            assert!(rename(root, "y.md", "Y.md").is_err());
            assert_eq!(fs::read(path("Y.md")).unwrap(), b"real");
            // 名字快到 255 字节的照样存得了
            let long = format!("{}.md", "长".repeat(84));
            temp.write(&long, b"old");
            let params = FsWrite {
                repo: root.into(),
                path: long.clone(),
                ..Default::default()
            };
            super::write(&params, b"new").unwrap();
            assert_eq!(fs::read(path(&long)).unwrap(), b"new");
        }
    }

    #[test]
    fn 新建时已经有了不盖掉_不留临时文件() {
        let temp = TempRepo::new();
        let params = FsWrite {
            repo: temp.repo().into(),
            path: "n.txt".into(),
            create: true,
            ..Default::default()
        };
        write(&params, b"first").unwrap();
        assert!(write(&params, b"second").is_err());
        assert_eq!(fs::read(temp.0.join("n.txt")).unwrap(), b"first");
        // 连着存好几次：每次的临时文件都收拾掉了
        for n in 0..5 {
            temp.write("n.txt", format!("v{n}").as_bytes());
        }
        let names: Vec<String> = list(temp.repo(), "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["n.txt"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_的设备名_数据流_结尾的点不算普通名字() {
        let root = r"C:\r";
        for bad in [
            "con", "CON.txt", "a/nul", "Com1.log", "lpt9", "a:b", "a.", "a ",
        ] {
            assert!(resolve(root, bad).is_err(), "{bad}");
        }
        for good in [
            "console.log",
            "com0",
            "com10",
            ".gitignore",
            "a.b.c",
            "auxiliary",
        ] {
            assert!(resolve(root, good).is_ok(), "{good}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn 按这个用户实际能不能写算只读() {
        use std::os::unix::fs::PermissionsExt as _;
        // root 什么都写得了，这个测试要用普通用户跑
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("用 root 跑的，跳过");
            return;
        }
        let repo = TempRepo::new();
        let root = repo.repo();
        repo.write("mine.txt", b"x");
        repo.write("ro.txt", b"x");
        fs::set_permissions(repo.0.join("ro.txt"), fs::Permissions::from_mode(0o444)).unwrap();
        fs::create_dir(repo.0.join("locked")).unwrap();
        fs::set_permissions(repo.0.join("locked"), fs::Permissions::from_mode(0o555)).unwrap();
        assert!(!stat(root, "mine.txt").unwrap().readonly);
        assert!(stat(root, "ro.txt").unwrap().readonly);
        assert!(stat(root, "locked").unwrap().readonly);
        let listed = list(root, "").unwrap();
        let flag = |name: &str| listed.iter().find(|e| e.name == name).unwrap().readonly;
        assert!((flag("ro.txt"), flag("locked"), flag("mine.txt")) == (true, true, false));
        // 让清理删得掉
        fs::set_permissions(repo.0.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn 悬空的符号链接照样写到它指向的位置() {
        let temp = TempRepo::new();
        std::os::unix::fs::symlink("target.txt", temp.0.join("link.txt")).unwrap();
        temp.write("link.txt", b"hello");
        assert_eq!(fs::read(temp.0.join("target.txt")).unwrap(), b"hello");
        assert!(
            fs::symlink_metadata(temp.0.join("link.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn 保存不改权限_符号链接写到它指向的文件() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = TempRepo::new();
        temp.write("run.sh", b"#!/bin/sh\n");
        let script = temp.0.join("run.sh");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        temp.write("run.sh", b"#!/bin/sh\necho hi\n");
        assert_eq!(
            fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o755
        );

        std::os::unix::fs::symlink("run.sh", temp.0.join("link.sh")).unwrap();
        temp.write("link.sh", b"new");
        assert!(
            fs::symlink_metadata(temp.0.join("link.sh"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&script).unwrap(), b"new");
        // 删链接不删它指向的文件
        remove(temp.repo(), "link.sh").unwrap();
        assert!(script.exists());
    }

    #[cfg(unix)]
    #[test]
    fn 改名盖掉文件时权限照被盖掉的() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = TempRepo::new();
        let path = |name: &str| temp.0.join(name);
        let set = |name: &str, mode: u32| {
            fs::set_permissions(path(name), fs::Permissions::from_mode(mode)).unwrap()
        };
        let mode = |name: &str| fs::metadata(path(name)).unwrap().permissions().mode() & 0o777;
        // Windows 上的程序存盘：写临时文件，再改名盖过去
        fs::write(path("run.sh"), "#!/bin/sh\n").unwrap();
        set("run.sh", 0o750);
        fs::write(path("run.sh.tmp"), "#!/bin/sh\necho hi\n").unwrap();
        set("run.sh.tmp", 0o644);
        rename_over(temp.repo(), "run.sh.tmp", "run.sh", true).unwrap();
        assert_eq!(fs::read(path("run.sh")).unwrap(), b"#!/bin/sh\necho hi\n");
        assert_eq!(mode("run.sh"), 0o750);
        // 改到一个没有的名字上：权限是它自己的
        fs::write(path("new.txt"), "x").unwrap();
        set("new.txt", 0o600);
        rename_over(temp.repo(), "new.txt", "moved.txt", true).unwrap();
        assert_eq!(mode("moved.txt"), 0o600);
        // 不照它的：是改名过来的那个自己的
        fs::write(path("next.sh"), "#!/bin/sh\n").unwrap();
        set("next.sh", 0o700);
        rename_over(temp.repo(), "next.sh", "moved.txt", false).unwrap();
        assert_eq!(mode("moved.txt"), 0o700);
    }

    /// 网页服务、Markdown 预览读的：跟着链接出了仓库、进了 `.git` 的都不给，指回仓库里的照常。
    #[test]
    fn 只认仓库里的_不跟着链接出去() {
        let repo = TempRepo::new();
        let outside = TempRepo::new();
        fs::write(outside.0.join("secret.txt"), b"s").unwrap();
        repo.write("a.html", b"<p>");
        fs::write(repo.0.join(".git").join("config"), b"c").unwrap();
        let got =
            |path: &str| read_confined(repo.repo(), path, 0, 10, None).map(|(_, bytes)| bytes);
        assert_eq!(got("a.html").unwrap(), b"<p>");
        assert!(got("").is_err());
        assert!(!stat_confined(repo.repo(), "nothing").unwrap().exists);
        assert!(got("nothing").is_err());
        assert!(stat_confined(repo.repo(), "").unwrap().dir);
        // 建链接要权限（Windows 上没开开发者模式时建不了）：建不了就只测上面这些
        let link = |target: &Path, name: &str| -> bool {
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(target, repo.0.join(name));
            #[cfg(windows)]
            let made = std::os::windows::fs::symlink_dir(target, repo.0.join(name));
            made.is_ok()
        };
        if !link(&outside.0, "out") {
            eprintln!("建不了符号链接，跳过链接那几项");
            return;
        }
        assert!(link(&repo.0.join(".git"), "g"));
        assert!(link(&repo.0, "self"));
        assert!(got("out/secret.txt").is_err());
        assert!(stat_confined(repo.repo(), "out").is_err());
        assert!(list_confined(repo.repo(), "out").is_err());
        assert!(got("g/config").is_err());
        assert_eq!(got("self/a.html").unwrap(), b"<p>");
        // 列目录时，指到外面的链接只有名字，看不出指向的东西
        let listed = list_confined(repo.repo(), "").unwrap();
        let out = listed.iter().find(|entry| entry.name == "out").unwrap();
        assert!(out.link && !out.dir && out.mtime == 0);
        let inner = listed.iter().find(|entry| entry.name == "self").unwrap();
        assert!(inner.link && inner.dir);
        // 文件页照旧跟着链接走
        assert_eq!(
            read(repo.repo(), "out/secret.txt", 0, 10, None).unwrap().1,
            b"s"
        );
    }

    /// 自己移进回收站（没有 gio 时）：重名的加编号，记录里有原来的路径（百分号编码）。
    #[cfg(unix)]
    #[test]
    fn 移进回收站_重名的加编号() {
        let repo = TempRepo::new();
        let trash = repo.0.join("trash");
        for _ in 0..2 {
            fs::write(repo.0.join("a b.txt"), b"x").unwrap();
            trash_into(&trash, &repo.0.join("a b.txt")).unwrap();
        }
        assert!(!repo.0.join("a b.txt").exists());
        assert!(trash.join("files").join("a b.txt").is_file());
        assert!(trash.join("files").join("a b.txt 2").is_file());
        let note = fs::read_to_string(trash.join("info").join("a b.txt 2.trashinfo")).unwrap();
        assert!(note.starts_with("[Trash Info]\nPath=/"), "{note}");
        assert!(note.contains("a%20b.txt\nDeletionDate=20"), "{note}");
        // 没有的移不了，也不留记录
        assert!(trash_into(&trash, &repo.0.join("none")).is_err());
        assert!(!trash.join("info").join("none.trashinfo").exists());
    }

    /// 命名管道打开就等着有人写：网页服务不读它，免得一个连接一直卡着。
    #[cfg(unix)]
    #[test]
    fn 只认仓库里的_不读命名管道() {
        use std::os::unix::ffi::OsStrExt as _;
        let repo = TempRepo::new();
        let fifo = std::ffi::CString::new(repo.0.join("pipe").as_os_str().as_bytes()).unwrap();
        // SAFETY: 以 0 结尾的路径
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let error = read_confined(repo.repo(), "pipe", 0, 10, None).unwrap_err();
        assert!(format!("{error:#}").contains("pipe"));
    }
}
