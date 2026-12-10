//! 这边（界面程序）存的登录密码、私钥口令：存在 Windows 凭据管理器里（「控制面板 › 凭据管理器 ›
//! Windows 凭据」的「普通凭据」），Linux 上存在钥匙圈（Secret Service）里，由系统按登录用户加密，
//! `settings.json` 里不存。
//!
//! 管理的主机的密码、口令由本机的 kuaid 存（表单经 `AppState::set_host_secret`），不走这里。这里
//! 管的是 SSH 页本机窗口里的主机；另外端口转发还在这边起 ssh，读管理的主机存着的那条（Windows 上
//! 本机的 kuaid 存的就是凭据管理器里的同一条）；2.1 以前 Linux 上存在钥匙圈里的从这里读出来交给
//! 本机的 kuaid（`AppState::hand_over_secrets`）。
//!
//! 每台主机一条，名字是 `kuai:server:<主机 id>`。环境变量 FR_SECRETS_PREFIX 可以换掉前面那段
//! （测试用，免得测试留下的和真的混在一起）。存的时候还记下它对哪种登录作数（见 [`binding`]），
//! 取的时候对一遍。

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

/// 存着的对哪种登录作数（见 [`fr_core::secrets::binding`]）。表单里改登录方式、地址、私钥文件时已经
/// 删掉了存着的，取的时候再对一遍防的是没删掉的：钥匙圈锁着删不了，手改了设置文件。
fn binding(server: &Server) -> String {
    fr_core::secrets::binding(login(server))
}

/// 存着的这条能不能给这台服务器用。
fn usable(server: &Server, entry: &Entry) -> bool {
    fr_core::secrets::usable(entry, login(server))
}

/// 存下（已有就换掉），记下它对哪种登录作数。可能要等：Linux 上还没有钥匙圈、钥匙圈锁着时弹系统的
/// 框等用户，不在界面线程上调。
pub fn set(server: &Server, secret: &str) -> Result<(), String> {
    imp::write(
        &target(&server.id),
        &server.destination,
        &binding(server),
        secret,
    )
}

/// 删掉；本来就没有也算成，删不掉（Linux 上钥匙圈锁着、用户没给解锁）报错。用户点了「清除」时用：
/// 锁着就弹框要解锁，不在界面线程上调。
pub fn forget(server_id: &str) -> Result<(), String> {
    imp::delete(&target(server_id), true)
}

/// 删掉，不弹框：钥匙圈锁着就留着（它只对存它时的那种登录作数，留着也不会交错）。
pub fn delete(server_id: &str) {
    if let Err(err) = imp::delete(&target(server_id), false) {
        log::warn!("没删掉服务器 {server_id} 存着的密码、口令：{err}");
    }
}

/// 凭据管理器里存着几条 Kuai 的密码、口令（包括设置里已经没有的服务器留下的）。
pub fn saved_count() -> usize {
    imp::list(&format!("{}*", prefix())).len()
}

/// 把 Kuai 存的密码、口令全删掉（卸载时问过人以后用）。
pub fn forget_all() {
    for name in imp::list(&format!("{}*", prefix())) {
        if let Err(err) = imp::delete(&name, false) {
            log::warn!("没删掉 {name}：{err}");
        }
    }
}

#[cfg(windows)]
mod imp {
    use fr_core::secrets::credman;

    use super::{Entry, Unavailable};

    pub(crate) fn write(
        target: &str,
        account: &str,
        binding: &str,
        secret: &str,
    ) -> Result<(), String> {
        credman::write(target, account, binding, secret)
    }

    pub(crate) fn read(target: &str) -> Result<Vec<Entry>, Unavailable> {
        credman::read(target).map_err(|err| {
            log::warn!("读不了凭据管理器：{err}");
            Unavailable
        })
    }

    /// 凭据管理器不会锁，`_ask` 用不着。
    pub(crate) fn delete(target: &str, _ask: bool) -> Result<(), String> {
        credman::delete(target)
    }

    pub(crate) fn list(filter: &str) -> Vec<String> {
        credman::list(filter)
    }
}

/// Linux：存进 Secret Service（GNOME 钥匙圈、KWallet，经 D-Bus），和 GPUI 用的是同一个库。每条带
/// 属性 `application=kuai`、`kuai-target=<凭据名>`；「用户名」那一栏记在 `account` 属性里，对哪种
/// 登录作数记在 `kuai-binding` 里。
///
/// 只有存、用户点了「清除」时才会弹系统的框：还没有钥匙圈时要设密码新建一个（只有存时），锁着时
/// （自动登录的桌面不会自动解锁）要密码解锁；用户不给就是没存上、没删掉。这两样在后台线程上做。
/// 读、列出、别的删除不弹框：每次连接都要读，在界面线程上；还没有钥匙圈当作没存，锁着当作不知道
/// （连接时照常问密码，表单里不提示「已保存」）。
#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;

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

    pub(crate) fn write(
        target: &str,
        account: &str,
        binding: &str,
        secret: &str,
    ) -> Result<(), String> {
        let attributes = HashMap::from([
            ("application", APPLICATION),
            ("kuai-target", target),
            ("account", account),
            ("kuai-binding", binding),
        ]);
        let wanted: HashMap<String, String> = attributes
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        run(async {
            let keyring = oo7::Keyring::new().await?;
            keyring.unlock().await?;
            // 先存新的，存上了再删旧的：存不上的话旧的还在。属性完全一样的是同一条，replace 当场
            // 换掉它；地址、登录方式变了是另一条，存好以后删掉
            let old = keyring.search_items(&mine(target)).await?;
            keyring
                .create_item(&format!("Kuai: {account}"), &attributes, secret, true)
                .await?;
            for item in old {
                // 读不出属性的不删：可能就是刚换掉的那条。删不掉也不算没存上，读的时候先用新存的。
                // 只比我们写的那几项：钥匙圈会自己加别的（GNOME 加 xdg:schema），原来整个比，刚换掉
                // 的那条也当成旧的删了
                match item.attributes().await {
                    Ok(found)
                        if wanted
                            .iter()
                            .all(|(key, value)| found.get(key) == Some(value)) => {}
                    Ok(_) => {
                        if let Err(err) = item.delete().await {
                            log::warn!("没删掉钥匙圈里 {target} 原来的那条：{err}");
                        }
                    }
                    Err(err) => log::warn!("读不了钥匙圈里 {target} 原来那条的属性：{err}"),
                }
            }
            oo7::Result::Ok(())
        })
        .map_err(|err| err.to_string())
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
            log::warn!("读不了钥匙圈：{err}");
            Err(Unavailable)
        })
    }

    /// 删掉这个名字的（不管存的时候的地址、登录方式）。钥匙圈锁着时 `ask` 就弹框要解锁，不然报错。
    pub(crate) fn delete(target: &str, ask: bool) -> Result<(), String> {
        let done = run(async {
            let Some((collection, locked)) = default_keyring().await? else {
                return Ok(Ok(()));
            };
            if locked {
                if !ask {
                    return Ok(Err(fr_core::i18n::tr("钥匙圈已锁定").to_string()));
                }
                collection.unlock(None).await?;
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

    pub(crate) fn write(_: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err(fr_core::i18n::tr("系统不支持保存密码").into())
    }
    pub(crate) fn read(_: &str) -> Result<Vec<Entry>, Unavailable> {
        Ok(Vec::new())
    }
    pub(crate) fn delete(_: &str, _: bool) -> Result<(), String> {
        Ok(())
    }
    pub(crate) fn list(_: &str) -> Vec<String> {
        Vec::new()
    }
}

/// 真的读写钥匙圈：要有桌面会话和 Secret Service（钥匙圈锁着时会弹框要密码），平时不跑。
/// `cargo test -p fr-app secrets -- --ignored`，在桌面的终端里运行。
#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::{Entry, Unavailable, imp};

    fn entry(secret: &str, account: &str, binding: &str) -> Entry {
        Entry {
            secret: secret.into(),
            account: account.into(),
            binding: Some(binding.into()),
        }
    }

    #[test]
    #[ignore = "要有桌面会话和钥匙圈"]
    fn 钥匙圈存取删() {
        let name = format!("kuai-test:{}", std::process::id());
        imp::write(&name, "me@10.0.0.1", "v1:aa", "第一个 密码").unwrap();
        assert_eq!(
            imp::read(&name),
            Ok(vec![entry("第一个 密码", "me@10.0.0.1", "v1:aa")])
        );
        // 同样的地址、登录方式再存：同一条换掉
        imp::write(&name, "me@10.0.0.1", "v1:aa", "又一个").unwrap();
        assert_eq!(
            imp::read(&name),
            Ok(vec![entry("又一个", "me@10.0.0.1", "v1:aa")])
        );
        // 地址、登录方式变了：存上新的、删掉旧的，不留两条
        imp::write(&name, "me@10.0.0.2", "v1:bb", "second").unwrap();
        assert_eq!(
            imp::read(&name),
            Ok(vec![entry("second", "me@10.0.0.2", "v1:bb")])
        );
        assert_eq!(
            imp::list("kuai-test:*")
                .iter()
                .filter(|n| **n == name)
                .count(),
            1
        );
        imp::delete(&name, false).unwrap();
        assert_eq!(imp::read(&name), Ok(vec![]));
        assert!(!imp::list("kuai-test:*").contains(&name));
        // 钥匙圈锁着时读、列出、不问人的删除都不弹框：读出来是「不知道」，删除报错。测完钥匙圈是
        // 锁着的（下次存时会要密码），这一条删不掉，用固定的名字，重复跑也只留这一条
        let locked = "kuai-test:locked";
        imp::write(locked, "me@10.0.0.1", "v1:aa", "x").unwrap();
        futures::executor::block_on(async {
            let service = oo7::dbus::Service::new().await.unwrap();
            let collection = service.with_alias("default").await.unwrap().unwrap();
            collection.lock(None).await.unwrap();
        });
        let started = std::time::Instant::now();
        assert_eq!(imp::read(locked), Err(Unavailable));
        assert!(imp::list("kuai-test:*").is_empty());
        assert!(imp::delete(locked, false).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
