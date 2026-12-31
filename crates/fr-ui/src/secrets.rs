//! 系统里存着的登录密码、私钥口令：Windows 凭据管理器里的普通凭据，Linux 钥匙圈（Secret Service）
//! 里的，由系统按登录用户加密。这边只读、删。
//!
//! 主机的密码、口令都由本机的 kuaid 存（管理的主机经 `AppState::set_host_secret`，远程页的主机经
//! `ssh_secret`）；Windows 上它存的就是凭据管理器里的这几条。这里用到的：端口转发还在这边起 ssh，
//! 读管理的主机存着的那条；以前 Linux 上存在钥匙圈里的读出来交给本机的 kuaid
//! （`AppState::hand_over_secrets`、`AppState::hand_over_ssh_secrets`）；卸载时清掉。
//!
//! 每台主机一条，名字是 `kuai:server:<主机 id>`。环境变量 FR_SECRETS_PREFIX 可以换掉前面那段
//! （测试用，免得测试留下的和真的混在一起）。存的时候记下了它对哪种登录作数（见
//! [`fr_core::secrets::binding`]），取的时候对一遍。

use fr_core::secrets::{Entry, Login};

use crate::settings::{Auth, Server};

/// 凭据名字前面那段。
fn prefix() -> String {
    std::env::var("FR_SECRETS_PREFIX").unwrap_or_else(|_| "kuai:server:".to_string())
}

/// 凭据的名字。
fn target(server_id: &str) -> String {
    format!("{}{server_id}", prefix())
}

/// 钥匙圈锁着、不可用，读不出来：不知道存没存。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unavailable;

/// 这台主机存着的密码、口令是什么情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// 存着，连接时会用
    Usable,
    /// 存着，但是给别的登录方式、地址或私钥文件存的，连接时不用
    Stale,
    /// 没存
    Absent,
    /// 读不了（Linux 的钥匙圈锁着、不可用）：不知道存没存
    Unknown,
}

/// 这台主机存着的密码、口令是什么情况（表单里要知道：提示「已保存」、改了登录方式要不要删）。
pub fn saved_for(server: &Server) -> Saved {
    match imp::read(&target(&server.id)) {
        Ok(entries) if entries.is_empty() => Saved::Absent,
        Ok(entries) if entries.iter().any(|entry| usable(server, entry)) => Saved::Usable,
        Ok(_) => Saved::Stale,
        Err(Unavailable) => Saved::Unknown,
    }
}

/// 连接这台服务器时用的密码或口令：只用对得上现在这种登录的（见 [`binding`]），没有就是 None，
/// 连接时再问。
pub(crate) fn for_server(server: &Server) -> Option<String> {
    imp::read(&target(&server.id))
        .ok()?
        .into_iter()
        .find(|entry| usable(server, entry))
        .map(|entry| entry.secret)
}

/// 这台服务器现在是哪种登录。
fn login(server: &Server) -> Login<'_> {
    Login {
        password_auth: server.auth == Auth::Password,
        destination: &server.destination,
        key_file: server.key_file(),
    }
}

/// 存着的这条能不能给这台服务器用。
fn usable(server: &Server, entry: &Entry) -> bool {
    fr_core::secrets::usable(entry, login(server))
}

/// 删掉，不弹框：钥匙圈锁着就留着（它只对存它时的那种登录作数，留着也不会交错）。
pub fn delete(server_id: &str) {
    if let Err(err) = imp::delete(&target(server_id)) {
        log::warn!("Could not delete saved password and passphrase for host {server_id}: {err}");
    }
}

/// 桌面（RDP）的登录存在哪一条：`kuai:desktop:<主机>`。
fn desktop_target(host: &str) -> String {
    let base = prefix();
    let base = base.strip_suffix("server:").unwrap_or(&base);
    format!("{base}desktop:{host}")
}

/// 主机 `host` 的桌面存着的用户名、密码。
pub fn desktop(host: &str) -> Option<(String, String)> {
    let entry = imp::read(&desktop_target(host)).ok()?.into_iter().next()?;
    Some((entry.account, entry.secret))
}

/// 存下桌面的用户名、密码；没给的删掉存着的。只有 Windows 的电脑版有桌面。
pub fn keep_desktop(host: &str, login: Option<(&str, &str)>) -> Result<(), String> {
    let target = desktop_target(host);
    match login {
        #[cfg(windows)]
        Some((user, password)) => {
            fr_core::secrets::credman::write(&target, user, "desktop", password)
        }
        #[cfg(not(windows))]
        Some(_) => Ok(()),
        None => imp::delete(&target),
    }
}

/// 存着的各条的名字。
fn saved() -> std::collections::BTreeSet<String> {
    let all = [format!("{}*", prefix()), desktop_target("*")];
    all.iter().flat_map(|filter| imp::list(filter)).collect()
}

/// 凭据管理器里存着几条 Kuai 的密码、口令（包括设置里已经没有的服务器留下的）。
pub fn saved_count() -> usize {
    saved().len()
}

/// 把 Kuai 存的密码、口令全删掉（卸载时问过人以后用）。
pub fn forget_all() {
    for name in saved() {
        if let Err(err) = imp::delete(&name) {
            log::warn!("Could not delete {name}: {err}");
        }
    }
}

#[cfg(windows)]
mod imp {
    use fr_core::secrets::credman;

    use super::{Entry, Unavailable};

    pub(crate) fn read(target: &str) -> Result<Vec<Entry>, Unavailable> {
        credman::read(target).map_err(|err| {
            log::warn!("Could not read Credential Manager: {err}");
            Unavailable
        })
    }

    pub(crate) fn delete(target: &str) -> Result<(), String> {
        credman::delete(target)
    }

    pub(crate) fn list(filter: &str) -> Vec<String> {
        credman::list(filter).unwrap_or_else(|err| {
            log::warn!("Could not read Credential Manager: {err}");
            Vec::new()
        })
    }
}

/// Linux：Secret Service（GNOME 钥匙圈、KWallet，经 D-Bus），和 GPUI 用的是同一个库。每条带属性
/// `application=kuai`、`kuai-target=<凭据名>`；「用户名」那一栏记在 `account` 属性里，对哪种登录
/// 作数记在 `kuai-binding` 里。
///
/// 读、列出、删除都不弹框：还没有钥匙圈当作没存，锁着当作不知道（下次再交给 kuaid）。
#[cfg(target_os = "linux")]
mod imp {
    use oo7::dbus::Collection;

    use super::{Entry, Unavailable};

    const APPLICATION: &str = "kuai";

    type DbusResult<T> = Result<T, oo7::dbus::Error>;

    fn run<T, E>(work: impl std::future::Future<Output = Result<T, E>>) -> Result<T, E> {
        futures::executor::block_on(work)
    }

    /// 一条凭据（不管存的时候的地址、登录方式）。
    fn mine(target: &str) -> [(&'static str, &str); 2] {
        [("application", APPLICATION), ("kuai-target", target)]
    }

    /// 默认的钥匙圈和它锁没锁；还没有是 None。不新建、不弹框解锁。
    async fn default_keyring() -> DbusResult<Option<(Collection, bool)>> {
        let service = oo7::dbus::Service::new().await?;
        let Some(collection) = service.with_alias("default").await? else {
            return Ok(None);
        };
        let locked = collection.is_locked().await?;
        Ok(Some((collection, locked)))
    }

    /// 存着的，新存的在前；还没有钥匙圈是空的，锁着、读不了是 Err。
    pub(crate) fn read(target: &str) -> Result<Vec<Entry>, Unavailable> {
        let found = run(async {
            let Some((collection, locked)) = default_keyring().await? else {
                return Ok(Ok(Vec::new()));
            };
            if locked {
                return Ok(Err(Unavailable));
            }
            let mut entries = Vec::new();
            for item in collection.search_items(&mine(target)).await? {
                if item.is_locked().await? {
                    return Ok(Err(Unavailable));
                }
                let mut attributes = item.attributes().await?;
                let Ok(secret) = String::from_utf8(item.secret().await?.to_vec()) else {
                    continue;
                };
                let entry = Entry {
                    secret,
                    account: attributes.remove("account").unwrap_or_default(),
                    binding: attributes
                        .remove("kuai-binding")
                        .filter(|text| !text.is_empty()),
                };
                entries.push((item.modified().await?, entry));
            }
            entries.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
            DbusResult::Ok(Ok(entries.into_iter().map(|(_, entry)| entry).collect()))
        });
        found.unwrap_or_else(|err| {
            log::warn!("Could not read keyring: {err}");
            Err(Unavailable)
        })
    }

    /// 删掉这个名字的（不管存的时候的地址、登录方式）。钥匙圈锁着时报错。
    pub(crate) fn delete(target: &str) -> Result<(), String> {
        let done = run(async {
            let Some((collection, locked)) = default_keyring().await? else {
                return Ok(Ok(()));
            };
            if locked {
                return Ok(Err(fr_core::i18n::tr("钥匙圈已锁定").to_string()));
            }
            for item in collection.search_items(&mine(target)).await? {
                item.delete(None).await?;
            }
            DbusResult::Ok(Ok(()))
        });
        done.unwrap_or_else(|err| Err(err.to_string()))
    }

    /// 名字匹配 `pattern` 的（只认末尾一个 `*` 当通配，和 Windows 的写法一样）。钥匙圈锁着时是空的。
    pub(crate) fn list(pattern: &str) -> Vec<String> {
        let prefix = pattern.strip_suffix('*');
        let found = run(async {
            let mut names = Vec::new();
            let Some((collection, false)) = default_keyring().await? else {
                return Ok(names);
            };
            for item in collection
                .search_items(&[("application", APPLICATION)])
                .await?
            {
                if let Some(name) = item.attributes().await?.remove("kuai-target") {
                    names.push(name);
                }
            }
            DbusResult::Ok(names)
        });
        found
            .unwrap_or_default()
            .into_iter()
            .filter(|name| match prefix {
                Some(prefix) => name.starts_with(prefix),
                None => name == pattern,
            })
            .collect()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::{Entry, Unavailable};

    pub(crate) fn read(_: &str) -> Result<Vec<Entry>, Unavailable> {
        Ok(Vec::new())
    }
    pub(crate) fn delete(_: &str) -> Result<(), String> {
        Ok(())
    }
    pub(crate) fn list(_: &str) -> Vec<String> {
        Vec::new()
    }
}
