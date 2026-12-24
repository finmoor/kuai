//! 存着的登录密码、私钥口令：对哪种登录作数（[`binding`]），和 Windows 上放它们的地方
//! （[`credman`]，凭据管理器）。kuaid（名单里的主机）和桌面端（SSH 页本机的主机）共用。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// 写成引用的密码：不存密码本身，登录、交给插件时才向密钥来源（插件的 `[[secret]]`）取。
///
/// 表单里密码类的值直接是它（[`crate::form`]）；存成一段文字的（主机的密码、口令）是它的 JSON（[`Self::text`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretRef {
    /// 哪个来源：`插件/编号`
    pub from: String,
    /// 那里的哪一条
    pub name: String,
}

impl SecretRef {
    pub fn of(value: &Value) -> Option<SecretRef> {
        let one = SecretRef::deserialize(value.as_object().map(|_| value)?).ok()?;
        (one.source().is_some() && !one.name.trim().is_empty()).then_some(one)
    }

    pub fn read(text: &str) -> Option<SecretRef> {
        let text = text.trim();
        let value: Value = text
            .starts_with('{')
            .then(|| serde_json::from_str(text).ok())??;
        SecretRef::of(&value)
    }

    /// 哪个插件的哪个来源。
    pub fn source(&self) -> Option<(&str, &str)> {
        (self.from.split_once('/')).filter(|(plugin, id)| !plugin.is_empty() && !id.is_empty())
    }

    pub fn value(&self) -> Value {
        serde_json::json!(self)
    }

    pub fn text(&self) -> String {
        self.value().to_string()
    }
}

/// 请求里的密码：一段文字，或者引用（写成对象的换成它的文字）。
pub fn given(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        value => SecretRef::of(value).map(|one| one.text()),
    }
}

/// 同 [`given`]，给 `serde(deserialize_with)` 用。
pub fn either<'de, D: serde::Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    let value = Value::deserialize(from)?;
    given(&value).ok_or_else(|| serde::de::Error::custom("应是文字，或 {from, name}"))
}

/// 存着的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub secret: String,
    /// 「用户名」一栏：存的时候的地址，给人看的
    pub account: String,
    /// 它对哪种登录作数（[`binding`]）；1.23 以前存的没有
    pub binding: Option<String>,
}

/// 一种登录：用密码还是私钥、地址、私钥文件（没指定的是默认密钥；用密码的不看）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Login<'a> {
    pub password_auth: bool,
    pub destination: &'a str,
    pub key_file: Option<&'a str>,
}

/// 存着的对哪种登录作数：密码对地址，私钥口令对私钥文件。存的时候记下这个摘要，取的时候对一遍，
/// 登录方式、地址、私钥文件改过就不用：私钥口令不会被当成密码交给主机，旧密码也不会交给新地址。
/// 存摘要是因为 Windows 凭据的备注一栏最多 256 个字符，放不下长路径。
pub fn binding(login: Login) -> String {
    let (kind, value) = match login.password_auth {
        true => ("password", login.destination),
        false => ("key", login.key_file.unwrap_or_default()),
    };
    digest(&format!("{kind}\n{value}"))
}

fn digest(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("v1:{hex}")
}

/// 插件连的主机：密码对连接方式和地址作数。
pub fn connect_binding(connect: &crate::store::Connect) -> String {
    digest(&format!("connect\n{}\n{}", connect.kind(), connect.address))
}

/// 名单里一台主机现在这种登录的 [`binding`]：kuaid 存、取都按它，客户端存密码时带上填的时候的那一份
/// 核对（见 [`crate::protocol::HostSecretSet::binding`]）。
pub fn binding_of(server: &crate::store::Server) -> String {
    binding(Login {
        password_auth: server.password_auth,
        destination: &server.destination,
        key_file: (server.identity_file.as_deref()).filter(|_| !server.password_auth),
    })
}

/// 存着的这条能不能给这种登录用（见 [`binding`]）。
pub fn usable(entry: &Entry, login: Login) -> bool {
    match &entry.binding {
        Some(saved) => *saved == binding(login),
        // 1.23 以前存的没记对哪种登录作数。Windows 上存、删都是当场做完的，留下的就是最后一次保存时
        // 那种登录方式的，按原来的规则认：密码只交给存它时的地址。别的系统上不用，连接时再问
        None => cfg!(windows) && (!login.password_auth || entry.account == login.destination),
    }
}

/// Windows 凭据管理器（「控制面板 › 凭据管理器 › Windows 凭据」的「普通凭据」），由系统按登录用户加密。
#[cfg(windows)]
pub mod credman {
    use core::ffi::c_void;
    use std::ptr::{null, null_mut};

    use super::Entry;

    /// `CREDENTIALW`
    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target_name: *const u16,
        comment: *const u16,
        last_written: [u32; 2],
        blob_size: u32,
        blob: *const u8,
        persist: u32,
        attribute_count: u32,
        attributes: *const c_void,
        target_alias: *const u16,
        user_name: *const u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
        fn CredReadW(
            target: *const u16,
            kind: u32,
            flags: u32,
            credential: *mut *mut Credential,
        ) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredEnumerateW(
            filter: *const u16,
            flags: u32,
            count: *mut u32,
            credentials: *mut *mut *mut Credential,
        ) -> i32;
        fn CredFree(buffer: *const c_void);
    }

    const CRED_TYPE_GENERIC: u32 = 1;
    /// 留在这台电脑上，不跟着漫游配置走
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    /// 系统规定一条凭据的内容最多这么多字节
    const MAX_BLOB: usize = 5 * 512;

    /// 没有这条凭据
    const ERROR_NOT_FOUND: i32 = 1168;
    /// 这个登录会话用不了凭据管理器：经 ssh 用密钥登录进来的会话没有解密用的凭据
    const ERROR_NO_SUCH_LOGON_SESSION: i32 = 1312;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attributes: *const c_void, owned: i32, name: *const u16) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn ReleaseMutex(handle: *mut c_void) -> i32;
    }

    const WAIT_OBJECT_0: u32 = 0;
    /// 占着它的进程没放就退出了：照样拿到了
    const WAIT_ABANDONED: u32 = 0x80;
    /// 等别的进程最多这么久，到了就不等了（照做，不因为排不上队就存不了、读不出）
    const QUEUE_WAIT_MS: u32 = 5000;

    /// 排着队的一次读写：丢掉时让给下一个。
    struct Queue {
        /// 这个登录会话里各个进程之间的那把锁（拿到了才有）
        shared: Option<usize>,
        _own: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Queue {
        fn drop(&mut self) {
            if let Some(handle) = self.shared {
                // SAFETY：是这个线程在 `queue` 里拿到的那把锁
                unsafe { ReleaseMutex(handle as *mut c_void) };
            }
        }
    }

    /// 下面几个函数一次只做一个：进程里各线程之间、这个登录会话里用它的各个进程（kuaid、Kuai、
    /// 测试）之间都排队。系统的凭据管理器经不起同时存删：各动各的凭据也会把刚删掉的那条又留下（删时
    /// 报成功、马上读也没有，过后又在），或者刚存的那条没存上。实测三个线程同时动，60 轮里 6 轮留下
    /// 删掉的；四个进程同时动，60 轮里 39 轮出错；排着队做没有。别的程序同时存删管不了。
    fn queue() -> Queue {
        static OWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        static SHARED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let own = OWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let handle = *SHARED.get_or_init(|| {
            let name = wide(r"Local\kuai-credman");
            // SAFETY：名字以 0 结尾；建不成返回空，下面当作没有这把锁
            unsafe { CreateMutexW(null(), 0, name.as_ptr()) as usize }
        });
        // SAFETY：句柄是上面建的，进程活着就一直有效
        let waited = match handle {
            0 => None,
            handle => Some(unsafe { WaitForSingleObject(handle as *mut c_void, QUEUE_WAIT_MS) }),
        };
        Queue {
            shared: matches!(waited, Some(WAIT_OBJECT_0 | WAIT_ABANDONED)).then_some(handle),
            _own: own,
        }
    }

    /// 刚才那次调用的错误，给人看的。
    fn last_error() -> (Option<i32>, String) {
        let err = std::io::Error::last_os_error();
        let text = match err.raw_os_error() {
            Some(ERROR_NO_SUCH_LOGON_SESSION) => crate::i18n::tr(
                "SSH 会话无法使用 Windows 凭据管理器。请在该主机上打开 Kuai 后重试。",
            )
            .to_string(),
            _ => err.to_string(),
        };
        (err.raw_os_error(), text)
    }

    /// 存下（同名的整条换掉，系统一次做完）。`binding` 记在备注一栏（凭据管理器里不显示）。
    pub fn write(target: &str, account: &str, binding: &str, secret: &str) -> Result<(), String> {
        // 内容按 UTF-16 存，和系统自己、别的程序存的普通凭据一样
        let blob: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if blob.len() > MAX_BLOB {
            return Err(crate::i18n::tr("内容过长，无法保存到 Windows 凭据管理器").into());
        }
        let (target, account, binding) = (wide(target), wide(account), wide(binding));
        let credential = Credential {
            flags: 0,
            kind: CRED_TYPE_GENERIC,
            target_name: target.as_ptr(),
            comment: binding.as_ptr(),
            last_written: [0; 2],
            blob_size: blob.len() as u32,
            blob: blob.as_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: null(),
            target_alias: null(),
            user_name: account.as_ptr(),
        };
        let _queue = queue();
        // SAFETY：结构里的指针都指向上面还活着的缓冲区，系统在调用期间把内容拷走
        if unsafe { CredWriteW(&credential, 0) } != 0 {
            Ok(())
        } else {
            Err(last_error().1)
        }
    }

    /// 存着的那条（同名的只有一条）；没有是空的，读不了（不是「没有这条」的错）是 Err（原因）。
    /// 内容不是 UTF-16 文本的当作没有。
    pub fn read(target: &str) -> Result<Vec<Entry>, String> {
        let target = wide(target);
        let mut found: *mut Credential = null_mut();
        let _queue = queue();
        // SAFETY：成功时 found 指向系统分配的一条凭据，读完用 CredFree 还回去
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 || found.is_null()
            {
                return match last_error() {
                    (Some(ERROR_NOT_FOUND), _) => Ok(Vec::new()),
                    (_, text) => Err(text),
                };
            }
            let credential = &*found;
            let bytes = if credential.blob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(credential.blob, credential.blob_size as usize)
            };
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let secret = String::from_utf16(&units).ok();
            let account = from_wide(credential.user_name).unwrap_or_default();
            let binding = from_wide(credential.comment).filter(|text| !text.is_empty());
            CredFree(found.cast());
            Ok(secret
                .map(|secret| Entry {
                    secret,
                    account,
                    binding,
                })
                .into_iter()
                .collect())
        }
    }

    /// 删掉；本来就没有也算成。
    pub fn delete(target: &str) -> Result<(), String> {
        let target = wide(target);
        let _queue = queue();
        // SAFETY：只传一个以 0 结尾的名字
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(());
        }
        match last_error() {
            (Some(ERROR_NOT_FOUND), _) => Ok(()),
            (_, text) => Err(text),
        }
    }

    /// 名字和 `filter`（末尾可以带 `*`）对得上的普通凭据的名字。读不了是 Err（原因）。
    pub fn list(filter: &str) -> Result<Vec<String>, String> {
        let filter = wide(filter);
        let mut count = 0u32;
        let mut items: *mut *mut Credential = null_mut();
        let _queue = queue();
        // SAFETY：成功时 items 指向 count 个凭据指针，名字是以 0 结尾的 UTF-16；
        // 读完整块用一次 CredFree 还回去。一条都没有时返回失败
        unsafe {
            if CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut items) == 0 || items.is_null() {
                return match last_error() {
                    (Some(ERROR_NOT_FOUND), _) => Ok(Vec::new()),
                    (_, text) => Err(text),
                };
            }
            let names = std::slice::from_raw_parts(items, count as usize)
                .iter()
                .filter(|item| !item.is_null() && (***item).kind == CRED_TYPE_GENERIC)
                .filter_map(|item| from_wide((**item).target_name))
                .collect();
            CredFree(items.cast());
            Ok(names)
        }
    }

    /// SAFETY：`ptr` 为空，或者指向以 0 结尾的 UTF-16
    unsafe fn from_wide(ptr: *const u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0;
        // SAFETY：见上，读到 0 为止
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY：前 len 个都在缓冲区里
        String::from_utf16(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn entry(secret: &str, account: &str, binding: Option<&str>) -> Entry {
            Entry {
                secret: secret.into(),
                account: account.into(),
                binding: binding.map(str::to_string),
            }
        }

        /// 测试用到的凭据：测试完了（成没成都一样）删掉，不留在这台电脑的凭据管理器里。
        struct Used(Vec<String>);

        impl Drop for Used {
            fn drop(&mut self) {
                for name in &self.0 {
                    let _ = delete(name);
                }
            }
        }

        #[test]
        fn 存进去读得出来_删了就没有() {
            let name = format!("kuai-test:unit-{}", std::process::id());
            let _used = Used(vec![name.clone()]);
            delete(&name).unwrap();
            assert_eq!(read(&name), Ok(vec![]));

            write(&name, "tester@example", "v1:aa", "p@ss 字 🔑").unwrap();
            assert_eq!(
                read(&name),
                Ok(vec![entry("p@ss 字 🔑", "tester@example", Some("v1:aa"))])
            );
            // 再存一次是换掉，对哪种登录作数也跟着换
            write(&name, "tester@other", "v1:bb", "second").unwrap();
            assert_eq!(
                read(&name),
                Ok(vec![entry("second", "tester@other", Some("v1:bb"))])
            );
            // 以前存的备注一栏是空的
            write(&name, "tester@other", "", "third").unwrap();
            assert_eq!(read(&name), Ok(vec![entry("third", "tester@other", None)]));

            delete(&name).unwrap();
            assert_eq!(read(&name), Ok(vec![]));
            // 删两次不出错
            delete(&name).unwrap();
        }

        #[test]
        fn 按前缀列出来() {
            let prefix = format!("kuai-test:list-{}:", std::process::id());
            let _used = Used(["a", "b"].map(|id| format!("{prefix}{id}")).to_vec());
            for id in ["a", "b"] {
                write(&format!("{prefix}{id}"), "tester", "v1:aa", "x").unwrap();
            }
            let mut names = list(&format!("{prefix}*")).unwrap();
            names.sort();
            assert_eq!(names, [format!("{prefix}a"), format!("{prefix}b")]);
            for name in names {
                delete(&name).unwrap();
            }
            assert_eq!(list(&format!("{prefix}*")), Ok(vec![]));
        }

        #[test]
        fn 太长的存不下() {
            let name = format!("kuai-test:long-{}", std::process::id());
            let _used = Used(vec![name.clone()]);
            assert!(write(&name, "tester", "v1:aa", &"x".repeat(2000)).is_err());
            assert_eq!(read(&name), Ok(vec![]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 引用_写成文字再读回来_别的都是密码() {
        let one = SecretRef {
            from: "onepassword/op".into(),
            name: "op://工作/数据库/密码".into(),
        };
        assert_eq!(SecretRef::read(&one.text()), Some(one.clone()));
        assert_eq!(SecretRef::of(&one.value()), Some(one));
        for text in [
            "",
            "p@ss",
            "{",
            "{}",
            r#"{"from":"a/b"}"#,
            r#"{"from":"a","name":"x"}"#,
            r#"{"from":"a/","name":"x"}"#,
            r#"{"from":"a/b","name":" "}"#,
            r#"{"from":"a/b","name":"x","more":1}"#,
            r#""{\"from\":\"a/b\",\"name\":\"x\"}""#,
        ] {
            assert_eq!(SecretRef::read(text), None, "{text}");
        }
    }

    fn saved_for(login: Login) -> Entry {
        Entry {
            secret: "s".into(),
            account: login.destination.into(),
            binding: Some(binding(login)),
        }
    }

    #[test]
    fn 只给存它时的那种登录用() {
        let password = Login {
            password_auth: true,
            destination: "me@10.0.0.1",
            key_file: None,
        };
        let entry = saved_for(password);
        assert!(usable(&entry, password));
        // 地址改了：旧密码不交给新地址
        let moved = Login {
            destination: "me@10.0.0.2",
            ..password
        };
        assert!(!usable(&entry, moved));
        // 换成私钥登录：密码不当口令用
        let key = Login {
            password_auth: false,
            destination: "me@10.0.0.1",
            key_file: Some("~/.ssh/a"),
        };
        assert!(!usable(&entry, key));
        // 私钥口令：换成密码登录不当密码交给主机，同一个地址也不行
        let passphrase = saved_for(key);
        assert!(usable(&passphrase, key));
        assert!(!usable(&passphrase, password));
        // 换了私钥文件不用；地址改了照用（口令只解本机的私钥，不发给主机）
        let other_key = Login {
            key_file: Some("~/.ssh/b"),
            ..key
        };
        assert!(!usable(&passphrase, other_key));
        let key_moved = Login {
            destination: "me@10.0.0.2",
            ..key
        };
        assert!(usable(&passphrase, key_moved));
        // 摘要的算法不能变：存着的都是照它记的（`sha256("password\n<地址>")`、`sha256("key\n<私钥文件>")`）
        assert_eq!(
            binding(password),
            "v1:b9b0b4b6f3ccbb5a65b59a5563fb0af70e4b04d5799091014cf735d9eccb3a20"
        );
        assert_eq!(
            binding(key),
            "v1:254117a5c10b44bcc55be3c774ddee22939009ea156d0134a306e12194db1673"
        );
    }

    #[test]
    fn 以前存的没记登录方式() {
        let server = Login {
            password_auth: true,
            destination: "me@10.0.0.1",
            key_file: None,
        };
        let old = |account: &str| Entry {
            secret: "s".into(),
            account: account.into(),
            binding: None,
        };
        // Windows 上按原来的规则认（密码只交给存它时的地址），别的系统上不用
        assert_eq!(usable(&old("me@10.0.0.1"), server), cfg!(windows));
        assert!(!usable(&old("me@10.0.0.2"), server));
        let key = Login {
            password_auth: false,
            ..server
        };
        assert_eq!(usable(&old("me@10.0.0.2"), key), cfg!(windows));
    }
}
