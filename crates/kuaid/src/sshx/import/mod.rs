//! SSH 页的导入、导出（`ssh.import.*`、`ssh.export`）。
//!
//! - 九种程序存的会话：读这台上的（注册表、程序的配置文件、`~/.ssh/config`），或桌面端选的文件、文件夹
//!   （内容交过来，在选文件的那台上读）。存着的密码能解的解出来；私钥文件读出来（PuTTY 的 `.ppk` 转成
//!   OpenSSH 的格式），认出指纹。
//! - 三种文件：electerm 的书签、CSV、Kuai 文件（[`kuai`]）。
//! - 读出来的交给 `fr_core::ssh_import`：对照主机表、存进主机表。导出见 [`export`]。

mod crypto;
mod csv;
pub mod export;
mod finalshell;
pub mod kuai;
mod moba;
mod openssh;
mod ppk;
mod putty;
#[cfg(windows)]
mod registry;
mod securecrt;
mod tabby;
mod windterm;
mod winscp;
mod xshell;
mod yaml;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ImportCount, ImportFile, ImportScan, SshImportRead};
use fr_core::ssh_import::{self, Batch, FILE_MAX, ImportKey, Source};
use fr_core::store::Store;

/// 读进来的文件：相对路径（`/` 分隔）和内容。
#[derive(Default)]
pub struct Files(Vec<(String, Vec<u8>)>);

/// 一个文件夹最多读这么多个文件、一共这么大
const FILES: usize = 4096;
const TOTAL: u64 = 64 << 20;

impl Files {
    /// 桌面端交过来的。
    pub fn upload(files: &[ImportFile]) -> Result<Files> {
        let mut out = Vec::with_capacity(files.len());
        for file in files {
            let Some(data) = fr_core::b64::decode(&file.data) else {
                bail!(tr("文件内容无法解码"));
            };
            out.push((file.path.replace('\\', "/"), data));
        }
        Ok(Files(out))
    }

    /// 这台上的一个文件，名字是它的文件名。没有、太大是 None。
    pub fn file(path: &Path) -> Option<Files> {
        let size = std::fs::metadata(path).ok()?.len();
        if size > FILE_MAX {
            return None;
        }
        let data = std::fs::read(path).ok()?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some(Files(vec![(name, data)]))
    }

    /// 这台上一个文件夹里的（含子文件夹），只要 `keep` 的（文件名，小写）。没有这个文件夹是 None。
    pub fn dir(root: &Path, keep: impl Fn(&str) -> bool) -> Option<Files> {
        if !root.is_dir() {
            return None;
        }
        let (mut out, mut total) = (Vec::new(), 0u64);
        let mut stack = vec![(root.to_path_buf(), String::new(), 0)];
        while let Some((dir, rel, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = match rel.is_empty() {
                    true => name.clone(),
                    false => format!("{rel}/{name}"),
                };
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() && depth < 8 {
                    stack.push((entry.path(), path, depth + 1));
                    continue;
                }
                let size = entry.metadata().map_or(u64::MAX, |meta| meta.len());
                if !kind.is_file() || !keep(&name.to_lowercase()) || size > FILE_MAX {
                    continue;
                }
                if out.len() >= FILES || total + size > TOTAL {
                    return Some(Files(out));
                }
                if let Ok(data) = std::fs::read(entry.path()) {
                    total += size;
                    out.push((path, data));
                }
            }
        }
        Some(Files(out))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(path, data)| (path.as_str(), data.as_slice()))
    }

    /// 文件名（小写）以 `ext` 结尾的。
    pub fn ending<'a>(&'a self, ext: &'a str) -> impl Iterator<Item = (&'a str, &'a [u8])> {
        self.iter()
            .filter(move |(path, _)| path.to_lowercase().ends_with(ext))
    }

    /// 选的是单个文件时就是它。
    pub fn first(&self) -> Option<&[u8]> {
        self.0.first().map(|(_, data)| data.as_slice())
    }
}

/// 路径里各级文件夹的名称（不含文件名）。
pub fn folders(path: &str) -> Vec<String> {
    let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
    parts.pop();
    parts.retain(|part| !part.is_empty());
    parts
}

/// 去掉扩展名的文件名。
pub fn stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

/// 文件的文字：带 BOM 的照 BOM；不带的先当 UTF-8，再看像不像 UTF-16LE，都不是按 GB18030。
pub fn text(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], le: bool| {
        let units: Vec<u16> = (bytes.chunks_exact(2))
            .map(|pair| match le {
                true => u16::from_le_bytes([pair[0], pair[1]]),
                false => u16::from_be_bytes([pair[0], pair[1]]),
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, false);
    }
    // 不带 BOM 的 UTF-16LE：奇数位上几乎都是 0
    let zeros = bytes
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|byte| **byte == 0)
        .count();
    if bytes.len() >= 4 && zeros * 8 > bytes.len() * 3 {
        return utf16(bytes, true);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    }
}

/// INI：各节（名称原样）和里面的各行（键原样、值去掉两头空白）。`;`、`#` 开头的是注释。
pub fn ini(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut sections: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            sections.push((name.to_string(), Vec::new()));
            continue;
        }
        if let (Some((key, value)), Some((_, lines))) = (line.split_once('='), sections.last_mut())
        {
            lines.push((key.trim().to_string(), value.trim().to_string()));
        }
    }
    sections
}

/// 一节里的某一项（键不分大小写）。
pub fn get<'a>(lines: &'a [(String, String)], key: &str) -> Option<&'a str> {
    (lines.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

/// 一个会话的各项：键小写。
pub type Fields = BTreeMap<String, String>;

/// 注册表里一个键下各个子键（会话）：名字原样，数写成十进制。没有这个键是 None。
#[cfg(windows)]
pub fn registry_sessions(path: &str) -> Option<Vec<(String, Fields)>> {
    let key = registry::Key::user(path)?;
    let sessions = (key.subkeys().into_iter())
        .filter_map(|name| {
            let values = key.sub(&name)?.values();
            let fields = (values.into_iter())
                .map(|(field, value)| (field.to_lowercase(), value.text()))
                .collect();
            Some((name, fields))
        })
        .collect();
    Some(sessions)
}

/// 导出的 `.reg` 文件里 `under` 下面的各个子键（会话）。
pub fn reg_sessions(text: &str, under: &str) -> Vec<(String, Fields)> {
    let mut sessions: Vec<(String, Fields)> = Vec::new();
    let mut current = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            let at = name.to_lowercase().find(&under.to_lowercase());
            let rest = at.map(|at| &name[at + under.len()..]);
            current = match rest.and_then(|rest| rest.strip_prefix('\\')) {
                Some(session) if !session.contains('\\') => {
                    sessions.push((session.to_string(), Fields::new()));
                    true
                }
                _ => false,
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| current) else {
            continue;
        };
        let key = key.trim().trim_matches('"').to_lowercase();
        let value = value.trim();
        let value = match value.strip_prefix("dword:") {
            Some(hex) => {
                u32::from_str_radix(hex.trim(), 16).map_or(String::new(), |n| n.to_string())
            }
            None => (value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"')))
            .unwrap_or(value)
            .replace("\\\\", "\u{0}")
            .replace("\\\"", "\"")
            .replace('\u{0}', "\\"),
        };
        if let Some((_, fields)) = sessions.last_mut() {
            fields.insert(key, value);
        }
    }
    sessions
}

/// 主目录。
pub fn home() -> PathBuf {
    PathBuf::from(fr_core::dir::home())
}

/// 环境变量里的文件夹（`APPDATA`、`LOCALAPPDATA`）；没设是 None。
pub fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 路径里的 `~`、`%VAR%`、`${VAR}`、`file:///` 展开。
pub fn expand(path: &str) -> PathBuf {
    let mut path = path.trim().trim_matches('"').to_string();
    if let Some(rest) = path.strip_prefix("file://") {
        // file:///C:/x 的盘符前多一个 /
        let rest = rest
            .strip_prefix('/')
            .filter(|rest| rest.get(1..2) == Some(":"))
            .unwrap_or(rest);
        path = percent_decode(rest);
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return home().join(rest);
    }
    let mut out = String::new();
    let mut rest = path.as_str();
    while let Some(at) = rest.find(['%', '$']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let var = match tail.as_bytes()[0] {
            b'%' => tail[1..].find('%').map(|end| (&tail[1..end + 1], end + 2)),
            _ => (tail.strip_prefix("${"))
                .and_then(|inner| inner.find('}').map(|end| (&inner[..end], end + 3))),
        };
        match var.and_then(|(name, len)| Some((std::env::var(name).ok()?, len))) {
            Some((value, len)) => {
                out.push_str(&value);
                rest = &tail[len..];
            }
            None => {
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    PathBuf::from(out)
}

/// `%XX` 换回字节（UTF-8）。
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 文件里写的私钥：记下路径，读的时候再认（[`resolve_keys`]）。
pub fn key_file(path: &str) -> Option<ImportKey> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let file = expand(path).to_string_lossy().into_owned();
    Some(ImportKey {
        name: stem(&file),
        file,
        ..ImportKey::default()
    })
}

/// 这台上某个程序存的会话，或选的文件里的。没装、没存会话是 None。
fn load(source: Source, files: Option<&Files>, passphrase: &str) -> Result<Option<Batch>> {
    let file_text = || files.and_then(Files::first).map(text).unwrap_or_default();
    Ok(match source {
        Source::Openssh => openssh::read(files),
        Source::Xshell => xshell::read(files),
        Source::Putty => putty::read(files),
        Source::Mobaxterm => moba::read(files),
        Source::Securecrt => securecrt::read(files),
        Source::Finalshell => finalshell::read(files),
        Source::Windterm => windterm::read(files),
        Source::Tabby => tabby::read(files),
        Source::Winscp => winscp::read(files),
        Source::Electerm => Some(
            ssh_import::parse_electerm(&file_text())
                .ok_or_else(|| anyhow::anyhow!(tr("所选文件不是 electerm 导出的书签")))?,
        ),
        Source::Csv => Some(csv::parse(&file_text())?),
        Source::Kuai => Some(kuai::open(&file_text(), passphrase)?),
    })
}

/// `ssh.import.scan`：这台上存着会话的程序，各有几台。
pub fn scan() -> ImportScan {
    let found = (Source::PROGRAMS.into_iter())
        .filter_map(|source| {
            let batch = load(source, None, "").ok().flatten()?;
            let count = batch.items.len();
            (count > 0).then_some(ImportCount { source, count })
        })
        .collect();
    ImportScan { found }
}

/// `ssh.import.read`：读出来，私钥认出指纹，对照这台的主机表。不要密码、私钥的去掉。
pub fn read(ask: &SshImportRead, store: &Store) -> Result<Batch> {
    if ask.source.is_file() && ask.files.is_empty() {
        bail!(tr("请选择文件"));
    }
    let files = match ask.files.is_empty() {
        true => None,
        false => Some(Files::upload(&ask.files)?),
    };
    let mut batch = load(ask.source, files.as_ref(), &ask.passphrase)?.unwrap_or_default();
    resolve_keys(&mut batch);
    ssh_import::settle(&mut batch.items, store);
    Ok(match (ask.hold, ask.secrets) {
        (true, _) => hold(batch),
        (false, true) => batch,
        (false, false) => batch.without_secrets(),
    })
}

/// 留下的批次（[`Batch::held`]）：留多久、最多留几批。
const HOLD_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const HOLDS: usize = 8;

static HELD: std::sync::Mutex<Vec<(String, std::time::Instant, Batch)>> =
    std::sync::Mutex::new(Vec::new());

/// 密码、私钥留在这里，给出去的不带。
fn hold(batch: Batch) -> Batch {
    let id = fr_core::askpass::random_token();
    let out = batch.held(&id);
    let mut held = HELD.lock().unwrap_or_else(|err| err.into_inner());
    held.retain(|(_, at, _)| at.elapsed() < HOLD_FOR);
    if held.len() >= HOLDS {
        held.remove(0);
    }
    held.push((id, std::time::Instant::now(), batch));
    out
}

/// 应用前取回留下的密码、私钥（`batch.hold`）；过期了（或这台重启过）报错，要重新读。
pub fn restore(batch: &mut Batch) -> Result<()> {
    let Some(id) = batch.hold.clone() else {
        return Ok(());
    };
    let held = HELD.lock().unwrap_or_else(|err| err.into_inner());
    let found = (held.iter()).find(|(have, at, _)| *have == id && at.elapsed() < HOLD_FOR);
    let Some((_, _, kept)) = found else {
        bail!(tr("读取的结果已过期，请重新读取"));
    };
    batch.restore(kept);
    Ok(())
}

/// 应用成功了：留下的不要了。
pub fn release(id: &str) {
    let mut held = HELD.lock().unwrap_or_else(|err| err.into_inner());
    held.retain(|(have, _, _)| have != id);
}

/// 私钥：文件读出来（`.ppk` 转成 OpenSSH 的格式），认出类型、指纹、公钥；读不了、认不出的不要。
fn resolve_keys(batch: &mut Batch) {
    let mut seen: BTreeMap<String, Option<ImportKey>> = BTreeMap::new();
    let keys = (batch.items.iter_mut().map(|item| &mut item.key))
        .chain(batch.groups.iter_mut().map(|group| &mut group.key));
    for slot in keys {
        let Some(key) = slot.take() else {
            continue;
        };
        let id = match &key.private {
            Some(private) => private.clone(),
            None => key.file.clone(),
        };
        let known = seen.entry(id).or_insert_with(|| resolve(key));
        *slot = known.clone();
    }
}

fn resolve(mut key: ImportKey) -> Option<ImportKey> {
    let private = match key.private.take() {
        Some(private) => private,
        None => {
            let path = Path::new(&key.file);
            let size = std::fs::metadata(path).ok()?.len();
            if size > 1 << 20 {
                return None;
            }
            std::fs::read_to_string(path).ok()?
        }
    };
    let private = match ppk::is_ppk(&private) {
        true => ppk::to_openssh(&private)?,
        false => private,
    };
    let public = match key.file.is_empty() {
        true => String::new(),
        false => std::fs::read_to_string(format!("{}.pub", key.file)).unwrap_or_default(),
    };
    let dir = super::vault::dir();
    let _ = std::fs::create_dir_all(&dir);
    let seen = super::vault::describe(&dir, private.as_bytes(), public.trim()).ok()?;
    key.kind = seen.kind;
    key.fingerprint = seen.fingerprint;
    key.public = seen.public;
    key.private = Some(private);
    Some(key)
}

#[cfg(test)]
mod tests;
