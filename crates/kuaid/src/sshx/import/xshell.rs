//! Xshell：会话是 `文档\NetSarang Computer\<版本>\Xshell\Sessions` 里的 `.xsh`（INI，UTF-16），文件夹即
//! 分组。密码用 RC4 加密：密钥是 SHA-256(SID 倒过来 + 用户名)（7 起）、SHA-256(用户名 + SID)、
//! SHA-256(SID)，后面带明文的 SHA-256，按它认对了哪一把；5.1 以前是固定密钥。设了主密码的解不出。

use fr_core::ssh_import::{Batch, Candidate, target_of};

use super::{Files, crypto, get, ini};

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let owned;
    let files = match files {
        Some(files) => files,
        None => {
            owned = locate()?;
            &owned
        }
    };
    let (user, sid) = account();
    Some(parse(files, &user, &sid))
}

/// 这台上的会话文件夹：版本新的在前，找到一个就用它。
fn locate() -> Option<Files> {
    let docs = documents()?;
    let dirs = ["8", "7", "6"]
        .iter()
        .map(|version| {
            docs.join("NetSarang Computer")
                .join(version)
                .join("Xshell")
                .join("Sessions")
        })
        .chain([docs.join("NetSarang").join("Xshell").join("Sessions")]);
    dirs.into_iter()
        .find_map(|dir| Files::dir(&dir, |name| name.ends_with(".xsh")))
}

/// 「文档」文件夹（可能被挪到别处，照注册表里登记的）。
pub fn documents() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let folders = super::registry::Key::user(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
        );
        let personal = folders.and_then(|key| {
            (key.values().into_iter())
                .find(|(name, _)| name == "Personal")
                .map(|(_, value)| value.text())
        });
        if let Some(path) = personal
            .map(|path| super::expand(&path))
            .filter(|path| path.is_dir())
        {
            return Some(path);
        }
        Some(super::home().join("Documents"))
    }
    #[cfg(not(windows))]
    None
}

/// 当前的 Windows 用户名和 SID。
fn account() -> (String, String) {
    let user = std::env::var("USERNAME").unwrap_or_default();
    #[cfg(windows)]
    let sid = crate::pipe::user_sid().unwrap_or_default();
    #[cfg(not(windows))]
    let sid = String::new();
    (user, sid)
}

pub fn parse(files: &Files, user: &str, sid: &str) -> Batch {
    let mut batch = Batch::default();
    for (path, data) in files.ending(".xsh") {
        let sections = ini(&super::text(data));
        let section = |name: &str| {
            (sections.iter())
                .find(|(section, _)| section.eq_ignore_ascii_case(name))
                .map(|(_, lines)| lines.as_slice())
                .unwrap_or_default()
        };
        let (conn, auth) = (section("CONNECTION"), section("CONNECTION:AUTHENTICATION"));
        let protocol = get(conn, "Protocol").unwrap_or("SSH");
        let port = get(conn, "Port").and_then(|port| port.parse().ok());
        let user_name = get(auth, "UserName").unwrap_or_default();
        let target = target_of(get(conn, "Host").unwrap_or_default(), user_name, port);
        let Some(target) = target.filter(|_| protocol.eq_ignore_ascii_case("SSH")) else {
            batch.skipped += 1;
            continue;
        };
        let password = (get(auth, "Password"))
            .filter(|text| !text.is_empty())
            .and_then(|text| decrypt(text, user, sid));
        // 登录方式：0 是密码；用 Xshell 自己的密钥库的导不过来
        let method = get(auth, "Method").unwrap_or("0");
        let password_auth = method == "0" || password.is_some();
        batch.items.push(Candidate {
            name: super::stem(path),
            destination: target,
            groups: super::folders(path),
            password_auth,
            has_password: password.is_some(),
            password,
            on: true,
            ..Candidate::default()
        });
    }
    batch
}

/// 解密码（base64）。
pub fn decrypt(text: &str, user: &str, sid: &str) -> Option<String> {
    let data = fr_core::b64::decode(text.trim())?;
    if data.len() > 32 {
        let (body, sum) = data.split_at(data.len() - 32);
        let reversed: String = sid.chars().rev().collect();
        let keys = [
            format!("{reversed}{user}"),
            format!("{user}{sid}"),
            sid.to_string(),
        ];
        for key in keys {
            let plain = crypto::rc4(&crypto::sha256(key.as_bytes()), body);
            if crypto::sha256(&plain) == sum {
                return String::from_utf8(plain).ok();
            }
        }
    }
    // 5.1 以前：固定密钥，没有校验；解出来得是看得见的字
    let plain = crypto::rc4(&crypto::md5(b"!X@s#h$e%l^l&"), &data);
    String::from_utf8(plain)
        .ok()
        .filter(|plain| !plain.is_empty() && plain.chars().all(|c| !c.is_control()))
}

/// 测试里造密码用（7 起的写法）。
#[cfg(test)]
pub fn encrypt(plain: &str, user: &str, sid: &str) -> String {
    let reversed: String = sid.chars().rev().collect();
    let key = crypto::sha256(format!("{reversed}{user}").as_bytes());
    let mut data = crypto::rc4(&key, plain.as_bytes());
    data.extend_from_slice(&crypto::sha256(plain.as_bytes()));
    fr_core::b64::encode(&data)
}
