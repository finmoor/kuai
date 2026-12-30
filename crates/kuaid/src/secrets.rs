//! 名单里的主机登录用的密码、私钥口令：存在拨号的这台电脑上。
//!
//! Windows 上在凭据管理器里（普通凭据 `kuai:server:<主机 id>`，由系统按登录用户加密；2.1 以前桌面端
//! 存的就是这几条，照用）。常驻进程在经 ssh 登录的会话里时用不了它（见
//! [`fr_core::secrets::credman`]）：读不出当作不知道，连接时问发起的前端。别的系统、测试实例（设了
//! `FR_KUAID_HOME`，不碰平时在用的那一套）是状态文件旁边的 `host-secrets.json`，只有自己能读。
//!
//! 每条记着它对哪种登录作数（[`binding_of`]），取的时候对一遍。接口上只能存、删、问有没有
//! （`host.secret.*`）；取只给拨号用。

use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::protocol::SecretStatus;
use fr_core::secrets::{self as kept, Entry, Login};
use fr_core::store::Server;
use serde::{Deserialize, Serialize};

use crate::private;

pub(crate) const FILE: &str = "host-secrets.json";

/// 存、删、取排着队做：「看一眼再删」（[`Secrets::drop_stale`]）中间不会插进一次保存
static LOCK: Mutex<()> = Mutex::new(());

pub struct Secrets(Place);

enum Place {
    /// Windows 凭据管理器：凭据的名字是这一段加主机的 id
    #[cfg(windows)]
    Credman(String),
    File(PathBuf),
}

/// 文件里的一条。
#[derive(Serialize, Deserialize)]
struct Kept {
    secret: String,
    /// 存的时候的地址，给人看的
    account: String,
    binding: String,
}

/// 这台主机现在是哪种登录。
fn login(server: &Server) -> Login<'_> {
    Login {
        password_auth: server.password_auth,
        destination: &server.destination,
        key_file: (server.identity_file.as_deref()).filter(|_| !server.password_auth),
    }
}

/// 给这台主机存的、输入的密码或口令对哪种登录作数：密码对地址，私钥口令对私钥文件
/// （[`fr_core::secrets::binding_of`]，客户端核对的也是它）。
pub fn binding_of(server: &Server) -> String {
    kept::binding_of(server)
}

/// 两份配置是不是同一种登录：给一份存的密码、口令对另一份还作不作数。
pub fn same_login(old: &Server, new: &Server) -> bool {
    binding_of(old) == binding_of(new)
}

impl Secrets {
    /// `store` 是状态文件的路径。
    pub fn new(store: &Path) -> Secrets {
        #[cfg(all(windows, not(test)))]
        if !crate::dirs::isolated() {
            return Secrets(Place::Credman("kuai:server:".into()));
        }
        Secrets(Place::File(store.with_file_name(FILE)))
    }

    /// 主机 `id` 存着的；读不了是 Err（原因）。持着 [`LOCK`] 调。
    fn read(&self, id: &str) -> Result<Vec<Entry>, String> {
        match &self.0 {
            #[cfg(windows)]
            Place::Credman(prefix) => kept::credman::read(&format!("{prefix}{id}")),
            Place::File(path) => {
                let mut all: BTreeMap<String, Kept> =
                    private::read(path).map_err(|err| format!("{err:#}"))?;
                let entry = all.remove(id).map(|kept| Entry {
                    secret: kept.secret,
                    account: kept.account,
                    binding: Some(kept.binding),
                });
                Ok(entry.into_iter().collect())
            }
        }
    }

    /// 删掉主机 `id` 存着的；本来就没有也算成。持着 [`LOCK`] 调。
    fn remove(&self, id: &str) -> Result<()> {
        match &self.0 {
            #[cfg(windows)]
            Place::Credman(prefix) => kept::credman::delete(&format!("{prefix}{id}"))
                .map_err(|err| anyhow::anyhow!("{err}")),
            Place::File(path) => {
                let mut all: BTreeMap<String, Kept> = private::read(path)?;
                if all.remove(id).is_none() {
                    return Ok(());
                }
                private::save(path, (!all.is_empty()).then_some(&all))
            }
        }
    }

    /// 连这台主机用的密码或口令：只给对得上它现在这种登录的；没有、读不了是 None（连接时再问）。
    pub fn get(&self, server: &Server) -> Option<String> {
        let _lock = LOCK.locked();
        let entries = self.read(&server.id).ok()?;
        (entries.into_iter())
            .find(|entry| kept::usable(entry, login(server)))
            .map(|entry| entry.secret)
    }

    pub fn status(&self, server: &Server) -> SecretStatus {
        let _lock = LOCK.locked();
        match self.read(&server.id) {
            Ok(entries) if entries.is_empty() => SecretStatus::Absent,
            Ok(entries) => match entries
                .iter()
                .any(|entry| kept::usable(entry, login(server)))
            {
                true => SecretStatus::Usable,
                false => SecretStatus::Stale,
            },
            Err(err) => {
                crate::daemon::log(&format!(
                    "Could not read saved password and passphrase for host {}: {err}",
                    server.id
                ));
                SecretStatus::Unknown
            }
        }
    }

    /// 存下（已有就换掉），记下它对这台主机现在这种登录作数。
    pub fn set(&self, server: &Server, secret: &str) -> Result<()> {
        let _lock = LOCK.locked();
        self.put(server, secret)
    }

    /// 同 [`Self::set`]，但已经存着对得上这台主机现在这种登录的就不换（返回假）：交接旧钥匙圈里的
    /// 时用，不盖掉新存的。看和存在同一把锁里。
    pub fn set_unless_usable(&self, server: &Server, secret: &str) -> Result<bool> {
        let _lock = LOCK.locked();
        let usable = (self.read(&server.id).ok())
            .is_some_and(|entries| entries.iter().any(|e| kept::usable(e, login(server))));
        if usable {
            return Ok(false);
        }
        self.put(server, secret).map(|()| true)
    }

    /// [`Self::set`]：持着 [`LOCK`] 调。
    fn put(&self, server: &Server, secret: &str) -> Result<()> {
        self.keep(&server.id, &server.destination, &binding_of(server), secret)
    }

    /// 存下一条。持着 [`LOCK`] 调。
    fn keep(&self, id: &str, account: &str, binding: &str, secret: &str) -> Result<()> {
        match &self.0 {
            #[cfg(windows)]
            Place::Credman(prefix) => {
                kept::credman::write(&format!("{prefix}{id}"), account, binding, secret)
                    .map_err(|err| anyhow::anyhow!("{err}"))
            }
            Place::File(path) => {
                // 读不出来就不存：照空表写回会冲掉别的主机存着的
                let mut all: BTreeMap<String, Kept> = private::read(path)?;
                let kept = Kept {
                    secret: secret.into(),
                    account: account.into(),
                    binding: binding.into(),
                };
                all.insert(id.into(), kept);
                private::save(path, Some(&all))
            }
        }
    }

    /// 主机的编号从 `from` 换成了 `to`：存着的跟过去。`to` 已经有了的用它的。
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let _lock = LOCK.locked();
        let read = |id: &str| self.read(id).map_err(|err| anyhow::anyhow!("{err}"));
        let Some(entry) = read(from)?.into_iter().next() else {
            return Ok(());
        };
        if let (true, Some(binding)) = (read(to)?.is_empty(), &entry.binding) {
            self.keep(to, &entry.account, binding, &entry.secret)?;
        }
        self.remove(from)
    }

    /// 删掉主机 `id` 存着的；本来就没有也算成。
    pub fn delete(&self, id: &str) -> Result<()> {
        let _lock = LOCK.locked();
        self.remove(id)
    }

    /// 这台主机的登录方式、地址、私钥文件改了：存着的要是不作数了就删掉。已经照新的存过的（另一个
    /// 前端刚保存的）留着；读不了的不动，取的时候反正要对一遍。
    pub fn drop_stale(&self, server: &Server) -> Result<()> {
        let _lock = LOCK.locked();
        let Ok(entries) = self.read(&server.id) else {
            return Ok(());
        };
        let stale = !entries.is_empty()
            && !entries
                .iter()
                .any(|entry| kept::usable(entry, login(server)));
        match stale {
            true => self.remove(&server.id),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str, destination: &str, password_auth: bool) -> Server {
        Server {
            id: id.into(),
            name: id.into(),
            destination: destination.into(),
            password_auth,
            ..Default::default()
        }
    }

    /// 存、取、换登录方式、删，两处存的地方都是这一套。
    fn round_trip(secrets: &Secrets, id: &str) {
        let host = server(id, "me@10.0.0.1", true);
        assert_eq!(secrets.status(&host), SecretStatus::Absent);
        assert_eq!(secrets.get(&host), None);
        // 没有的：没什么可清的
        secrets.drop_stale(&host).unwrap();
        secrets.set(&host, "p@ss 字").unwrap();
        assert_eq!(secrets.status(&host), SecretStatus::Usable);
        assert_eq!(secrets.get(&host).as_deref(), Some("p@ss 字"));
        // 再存是换掉
        secrets.set(&host, "second").unwrap();
        assert_eq!(secrets.get(&host).as_deref(), Some("second"));
        // 还作数的不清
        secrets.drop_stale(&host).unwrap();
        assert_eq!(secrets.get(&host).as_deref(), Some("second"));

        // 地址改了：旧密码不交给新地址；换成密钥登录：密码不当口令用
        let moved = server(id, "me@10.0.0.2", true);
        assert!(!same_login(&host, &moved));
        assert_eq!(secrets.status(&moved), SecretStatus::Stale);
        assert_eq!(secrets.get(&moved), None);
        let keyed = server(id, "me@10.0.0.1", false);
        assert!(!same_login(&host, &keyed));
        assert_eq!(secrets.get(&keyed), None);
        // 私钥口令对私钥文件：地址改了照用，换了私钥不用
        secrets.set(&keyed, "口令").unwrap();
        let keyed_moved = server(id, "me@10.0.0.2", false);
        assert!(same_login(&keyed, &keyed_moved));
        assert_eq!(secrets.get(&keyed_moved).as_deref(), Some("口令"));
        let other_key = Server {
            identity_file: Some("~/.ssh/other".into()),
            ..keyed.clone()
        };
        assert!(!same_login(&keyed, &other_key));
        assert_eq!(secrets.status(&other_key), SecretStatus::Stale);
        assert_eq!(secrets.get(&host), None);

        // 不作数了的清掉
        secrets.drop_stale(&other_key).unwrap();
        assert_eq!(secrets.status(&keyed), SecretStatus::Absent);
        secrets.set(&keyed, "口令").unwrap();
        secrets.delete(id).unwrap();
        assert_eq!(secrets.status(&keyed), SecretStatus::Absent);
        // 删两次不出错
        secrets.delete(id).unwrap();
    }

    #[test]
    fn 存在文件里_只有自己能读_都删了文件也不留() {
        let dir = std::env::temp_dir().join(format!("kuaid-host-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let secrets = Secrets::new(&dir.join("workspaces.json"));
        let file = dir.join(FILE);
        round_trip(&secrets, "s1");
        assert!(!file.exists());

        // 各台各存各的
        let (a, b) = (server("s1", "a@h", true), server("s2", "b@h", true));
        secrets.set(&a, "pa").unwrap();
        secrets.set(&b, "pb").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        secrets.delete("s1").unwrap();
        assert_eq!(secrets.get(&a), None);
        assert_eq!(secrets.get(&b).as_deref(), Some("pb"));
        secrets.delete("s2").unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 文件读不出来_不当成空的整份写回() {
        let dir =
            std::env::temp_dir().join(format!("kuaid-host-secrets-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = Secrets::new(&dir.join("workspaces.json"));
        let file = dir.join(FILE);
        let a = server("s1", "a@h", true);
        // 内容认不出：存、删都报错，原文件不动；状态是「不知道」，不说成「没存」
        std::fs::write(&file, "{ 写到一半").unwrap();
        assert!(secrets.set(&a, "pa").is_err());
        assert!(secrets.delete("s2").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ 写到一半");
        assert_eq!(secrets.status(&a), SecretStatus::Unknown);
        assert_eq!(secrets.get(&a), None);
        // 读不了（这里拿目录顶着）：同样不写
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(secrets.set(&a, "pa").is_err());
        assert!(file.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn 存在凭据管理器里() {
        // 测试没成也删掉，不留在这台电脑的凭据管理器里
        struct Used(String);
        impl Drop for Used {
            fn drop(&mut self) {
                let _ = kept::credman::delete(&self.0);
            }
        }
        let prefix = format!("kuai-test:kuaid-{}:", std::process::id());
        let _used = Used(format!("{prefix}s1"));
        let secrets = Secrets(Place::Credman(prefix.clone()));
        round_trip(&secrets, "s1");
        assert_eq!(kept::credman::list(&format!("{prefix}*")), Ok(vec![]));
    }
}
