//! Kuai 保存的密钥（[`Store::keys`]）：私钥放在状态文件旁边的 `ssh-keys/<id>`，公钥在 `<id>.pub`，只有
//! 当前用户能读；和列表一起在各台主机之间同步（私钥的内容随密码一起交换，见 `super::secrets`）。连接时
//! 交给 ssh（`-i`，[`key_file`]）。
//!
//! 升级上来的主机、分组填的是私钥文件的路径（[`Host::legacy_key_file`]）：常驻进程启动时导入成密钥
//! （同一把按指纹认），改填密钥（[`migrate`]）。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::SshKey;
use fr_core::store::{Host, Key, Op, Store};
use fr_core::tf;

/// 放密钥的目录名（在状态文件旁边）
pub const FOLDER: &str = "ssh-keys";

static DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// 常驻进程启动时定下放密钥的目录（`store` 是状态文件）。
pub fn init(store: &Path) {
    let _ = DIR.set(store.with_file_name(FOLDER));
}

/// 测试里这个线程用的密钥目录。
#[cfg(test)]
pub fn set_test_dir(dir: Option<PathBuf>) {
    TEST_DIR.with(|cell| *cell.borrow_mut() = dir);
}

/// 放密钥的目录。
pub fn dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_DIR.with(|cell| cell.borrow().clone()) {
        return dir;
    }
    DIR.get()
        .cloned()
        .unwrap_or_else(|| fr_core::store::dir().join(FOLDER))
}

/// 密钥 `id` 的私钥文件。
pub fn file_of(dir: &Path, id: &str) -> PathBuf {
    dir.join(id)
}

/// 主机（套上分组、默认值以后的，[`Store::resolved`]）连接时交给 ssh 的私钥文件：选了密钥、本机有这个
/// 文件才有。还没同步过来的不给，ssh 照它默认的试。
pub fn key_file(host: &Host) -> Option<String> {
    let id = host.key.as_deref()?;
    let path = file_of(&dir(), id);
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

/// 私钥的内容（同步用）；没有是 None。
pub fn read(dir: &Path, id: &str) -> Option<String> {
    std::fs::read_to_string(file_of(dir, id)).ok()
}

/// 写下密钥 `key` 的私钥（同步来的、新导入的），公钥一起写。
pub fn write(dir: &Path, key: &Key, private: &str) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let path = file_of(dir, &key.id);
    if std::fs::read_to_string(&path).is_ok_and(|now| now == private) {
        return Ok(());
    }
    let temp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temp);
    super::keys::write_new(&temp, private.as_bytes(), true)?;
    std::fs::rename(&temp, &path).with_context(|| tf!("无法写入 {path}", path = path.display()))?;
    if !key.public.trim().is_empty() {
        let public = format!("{}\n", key.public.trim());
        let _ = std::fs::write(path.with_extension("pub"), public);
    }
    Ok(())
}

/// 删掉密钥 `id` 的文件。
pub fn remove(dir: &Path, id: &str) {
    let path = file_of(dir, id);
    let _ = std::fs::remove_file(path.with_extension("pub"));
    let _ = std::fs::remove_file(path);
}

/// 密钥 `from` 的文件改成 `to` 的（同步时改了 id、并掉的重复项）；`to` 已经有了就删掉 `from` 的。
pub fn rename(dir: &Path, from: &str, to: &str) {
    let (old, new) = (file_of(dir, from), file_of(dir, to));
    if !old.is_file() {
        return;
    }
    match new.is_file() {
        true => remove(dir, from),
        false => {
            let _ = std::fs::rename(old.with_extension("pub"), new.with_extension("pub"));
            let _ = std::fs::rename(&old, &new);
        }
    }
}

/// 列表里没有了的密钥，文件也删掉（漏删的）。刚写下的不动：加密钥时先写文件、再改列表。
pub fn prune(dir: &Path, store: &Store) {
    sweep(dir, store, std::time::Duration::from_secs(60));
}

fn sweep(dir: &Path, store: &Store, settle: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = name.strip_suffix(".pub").unwrap_or(&name);
        let age = (entry.metadata().and_then(|meta| meta.modified()))
            .ok()
            .and_then(|at| at.elapsed().ok())
            .unwrap_or_default();
        // `.work`、写到一半的 `.tmp` 不动
        let ours = !name.starts_with('.') && !name.ends_with(".tmp");
        if ours && store.key(id).is_none() && age >= settle {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 临时放私钥的目录（密钥目录下的 `.work` 里，不放到公共的临时目录），用完删掉。
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(dir: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let at = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir
            .join(".work")
            .join(format!("{}-{at}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)
            .with_context(|| tf!("无法创建 {path}", path = path.display()))?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 认一个私钥：类型、指纹、公钥。`private` 是内容，`public` 是给的公钥（没给从私钥里取）。
pub fn describe(dir: &Path, private: &[u8], public: &str) -> Result<SshKey> {
    let scratch = Scratch::new(dir)?;
    let name = super::keys::import(scratch.path(), "key", private, public)?;
    let found = super::keys::list(scratch.path())
        .into_iter()
        .find(|key| key.name == name);
    match found {
        Some(key) if !key.fingerprint.is_empty() => Ok(key),
        _ => bail!(tr("无法识别的私钥")),
    }
}

/// 加一把密钥：私钥 `private`（`public` 是公钥，空着从私钥里取），名称 `name`。指纹和已有的一样就用
/// 那一把（这台还没有它的私钥的补上）。返回要执行的改动（新加的才有）和密钥。
pub fn add(
    dir: &Path,
    store: &Store,
    name: &str,
    private: &[u8],
    public: &str,
) -> Result<(Vec<Op>, Key)> {
    let seen = describe(dir, private, public)?;
    let text = String::from_utf8_lossy(private).into_owned();
    if let Some(key) = store
        .keys
        .iter()
        .find(|key| key.fingerprint == seen.fingerprint)
    {
        if read(dir, &key.id).is_none() {
            write(dir, key, &text)?;
        }
        return Ok((Vec::new(), key.clone()));
    }
    let id = fr_core::ssh_import::new_ids(store, 'k', 1, |id| store.key(id).is_some()).remove(0);
    let key = Key {
        id,
        name: name.trim().to_string(),
        kind: seen.kind,
        fingerprint: seen.fingerprint,
        public: seen.public,
        encrypted: text.contains("ENCRYPTED") || encrypted_openssh(&text),
        default: store.keys.is_empty(),
    };
    write(dir, &key, &text)?;
    Ok((vec![Op::PutKey { key: key.clone() }], key))
}

/// OpenSSH 新格式的私钥设没设口令：加密方式不是 `none`。
fn encrypted_openssh(text: &str) -> bool {
    let body: String = (text.lines())
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let Some(bytes) = fr_core::b64::decode(body.trim()) else {
        return false;
    };
    // "openssh-key-v1\0" 之后是加密方式的名字（4 字节长度加内容）
    let magic = b"openssh-key-v1\0";
    let Some(rest) = bytes.strip_prefix(magic) else {
        return false;
    };
    let Some(len) = rest
        .get(..4)
        .map(|n| u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize)
    else {
        return false;
    };
    rest.get(4..4 + len).is_some_and(|cipher| cipher != b"none")
}

/// 升级上来的主机、分组：填的私钥文件在本机的，导入成密钥（同一把按指纹认），改填密钥；不在本机的
/// 丢掉（ssh 照默认的试）。返回要执行的改动。
pub fn migrate(dir: &Path, store: &Store) -> Vec<Op> {
    let mut store = store.clone();
    let mut ops = Vec::new();
    for index in 0..store.groups.len() {
        let Some(file) = store.groups[index].legacy_key_file.take() else {
            continue;
        };
        let mut group = store.groups[index].clone();
        if group.key.is_none() {
            group.key = adopt(dir, &mut store, &file, &mut ops);
        }
        ops.push(Op::PutGroup { group });
    }
    for index in 0..store.hosts.len() {
        let Some(file) = store.hosts[index].legacy_key_file.take() else {
            continue;
        };
        let mut host = store.hosts[index].clone();
        if host.key.is_none() {
            host.key = adopt(dir, &mut store, &file, &mut ops);
        }
        ops.push(Op::PutHost { host });
    }
    ops
}

/// 把私钥文件 `file` 导入成密钥（已有同一把的用那一把），改动记进 `ops`、也做在 `store` 上。返回密钥的 id；
/// 读不到、认不出是 None。
fn adopt(dir: &Path, store: &mut Store, file: &str, ops: &mut Vec<Op>) -> Option<String> {
    let path = expand(file);
    let private = std::fs::read(&path).ok()?;
    let public = std::fs::read_to_string(format!("{}.pub", path.display())).unwrap_or_default();
    let name = path.file_name()?.to_string_lossy().into_owned();
    let (more, key) = add(dir, store, &name, &private, &public).ok()?;
    let _ = store.apply(&more, cfg!(windows));
    ops.extend(more);
    Some(key.id)
}

/// 路径开头的 `~` 换成主目录。
fn expand(file: &str) -> PathBuf {
    let file = file.trim();
    match file.strip_prefix("~/").or_else(|| file.strip_prefix("~\\")) {
        Some(rest) => PathBuf::from(fr_core::dir::home()).join(rest),
        None => PathBuf::from(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Group;

    /// 测试用的目录，测完删掉。
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("kuaid-vault-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 用 ssh-keygen 生成一把，返回私钥文件。
    fn generated(dir: &Path, name: &str) -> PathBuf {
        super::super::keys::generate(dir, name, "ed25519", "").unwrap();
        dir.join(name)
    }

    #[test]
    fn 加密钥_同一把按指纹认_第一把是默认() {
        let home = Dir::new("add");
        let vault = home.0.join(FOLDER);
        let file = generated(&home.0, "id_work");
        let private = std::fs::read(&file).unwrap();
        let mut store = Store::default();
        let (ops, key) = add(&vault, &store, " work ", &private, "").unwrap();
        assert_eq!(
            (key.name.as_str(), key.default, key.encrypted),
            ("work", true, false)
        );
        assert!(
            key.fingerprint.starts_with("SHA256:") && key.public.starts_with("ssh-ed25519 "),
            "{key:?}"
        );
        assert_eq!(
            read(&vault, &key.id).as_deref(),
            Some(String::from_utf8_lossy(&private).as_ref())
        );
        store.apply(&ops, false).unwrap();
        // 再加同一把：用已有的，没有改动；这台没有私钥的补上
        remove(&vault, &key.id);
        let (again, same) = add(&vault, &store, "other", &private, "").unwrap();
        assert!(again.is_empty());
        assert_eq!(same.id, key.id);
        assert!(read(&vault, &key.id).is_some());
        // 第二把不是默认
        let second = std::fs::read(generated(&home.0, "id_second")).unwrap();
        let (_, second) = add(&vault, &store, "second", &second, "").unwrap();
        assert!(!second.default);
        // 不是私钥的不收；临时目录用完删掉
        assert!(add(&vault, &store, "bad", b"hello", "").is_err());
        let work = std::fs::read_dir(vault.join(".work")).map_or(0, |dir| dir.count());
        assert_eq!(work, 0);
    }

    #[test]
    fn 升级上来的私钥文件导入成密钥() {
        let home = Dir::new("migrate");
        let vault = home.0.join(FOLDER);
        let file = generated(&home.0, "id_prod").display().to_string();
        let store = Store {
            groups: vec![Group {
                id: "g".into(),
                name: "生产".into(),
                legacy_key_file: Some(file.clone()),
                ..Group::default()
            }],
            hosts: vec![
                Host {
                    id: "web".into(),
                    destination: "web.example".into(),
                    legacy_key_file: Some(file.clone()),
                    ..Host::default()
                },
                // 文件不在这台上的：丢掉，ssh 照默认的试
                Host {
                    id: "db".into(),
                    destination: "db.example".into(),
                    legacy_key_file: Some(home.0.join("missing").display().to_string()),
                    ..Host::default()
                },
            ],
            ..Store::default()
        };
        let mut migrated = store.clone();
        migrated.apply(&migrate(&vault, &store), false).unwrap();
        // 同一个文件只导入一把
        assert_eq!(migrated.keys.len(), 1);
        let id = migrated.keys[0].id.clone();
        assert_eq!(migrated.keys[0].name, "id_prod");
        assert_eq!(
            migrated.group("g").unwrap().key.as_deref(),
            Some(id.as_str())
        );
        assert_eq!(
            migrated.host("web").unwrap().key.as_deref(),
            Some(id.as_str())
        );
        assert_eq!(migrated.host("db").unwrap().key, None);
        // 写回去不再带私钥文件
        let saved = serde_json::to_string(&migrated).unwrap();
        assert!(!saved.contains("identity_file"));
        assert!(read(&vault, &id).is_some());
    }

    #[test]
    fn 列表里没有了的私钥删掉() {
        let home = Dir::new("prune");
        let vault = home.0.join(FOLDER);
        let key = |id: &str| Key {
            id: id.into(),
            public: "ssh-ed25519 AAAA".into(),
            ..Key::default()
        };
        write(&vault, &key("k1"), "private 1\n").unwrap();
        write(&vault, &key("k2"), "private 2\n").unwrap();
        std::fs::create_dir_all(vault.join(".work").join("x")).unwrap();
        let store = Store {
            keys: vec![key("k1")],
            ..Store::default()
        };
        // 刚写下的不动
        prune(&vault, &store);
        assert!(read(&vault, "k2").is_some());
        sweep(&vault, &store, std::time::Duration::ZERO);
        assert!(read(&vault, "k1").is_some() && vault.join("k1.pub").is_file());
        assert!(read(&vault, "k2").is_none() && !vault.join("k2.pub").exists());
        assert!(vault.join(".work").is_dir());
        // 改 id：文件跟着改；新的已经有了就删掉旧的
        rename(&vault, "k1", "k9");
        assert!(read(&vault, "k1").is_none() && read(&vault, "k9").is_some());
        assert!(vault.join("k9.pub").is_file());
        write(&vault, &key("k8"), "private 8\n").unwrap();
        rename(&vault, "k8", "k9");
        assert_eq!(read(&vault, "k9").as_deref(), Some("private 1\n"));
        assert!(read(&vault, "k8").is_none());
        // 连接时交给 ssh 的：选了、这台有文件的才给
        set_test_dir(Some(vault.clone()));
        let host = |key: Option<&str>| Host {
            key: key.map(str::to_string),
            ..Host::default()
        };
        assert!(key_file(&host(Some("k9"))).is_some_and(|file| file.ends_with("k9")));
        assert_eq!(key_file(&host(Some("k2"))), None);
        assert_eq!(key_file(&host(None)), None);
        set_test_dir(None);
    }

    #[test]
    fn 认出私钥设没设口令() {
        let field = |bytes: &[u8]| [&(bytes.len() as u32).to_be_bytes()[..], bytes].concat();
        let private = |cipher: &[u8]| {
            let blob = [&b"openssh-key-v1\0"[..], &field(cipher), &field(b"none")].concat();
            let body = fr_core::b64::encode(&blob);
            format!(
                "-----BEGIN OPENSSH PRIVATE KEY-----\n{body}\n-----END OPENSSH PRIVATE KEY-----\n"
            )
        };
        assert!(encrypted_openssh(&private(b"aes256-ctr")));
        assert!(!encrypted_openssh(&private(b"none")));
        assert!(!encrypted_openssh("not a key"));
    }
}
