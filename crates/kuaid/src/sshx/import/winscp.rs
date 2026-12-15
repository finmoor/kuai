//! WinSCP：会话在注册表 `HKCU\Software\Martin Prikryl\WinSCP 2\Sessions`，或 `WinSCP.ini` 的
//! `[Sessions\…]` 里（便携版、选「存到 INI 文件」的）；名字是 `文件夹/子文件夹/名称`，转义过。FTP、
//! WebDAV、S3 的不要。密码是简单的异或（密钥是用户名加地址）；设了主密码的解不出。

use fr_core::ssh_import::{Batch, Candidate, target_of};

use super::{Fields, Files, get, ini};

#[cfg(windows)]
const KEY: &str = r"Software\Martin Prikryl\WinSCP 2";

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let (sessions, master) = match files {
        Some(files) => from_ini(&super::text(files.first()?)),
        None => locate()?,
    };
    Some(parse(sessions, master))
}

/// 返回各会话，和设没设主密码。
fn locate() -> Option<(Vec<(String, Fields)>, bool)> {
    #[cfg(windows)]
    if let Some(sessions) = super::registry_sessions(&format!(r"{KEY}\Sessions")) {
        let security = super::registry::Key::user(&format!(r"{KEY}\Configuration\Security"));
        let master = security.is_some_and(|key| {
            (key.values().iter()).any(|(name, value)| {
                name.eq_ignore_ascii_case("UseMasterPassword")
                    && *value == super::registry::Value::Number(1)
            })
        });
        return Some((sessions, master));
    }
    let ini = super::env_dir("APPDATA")?.join("WinSCP.ini");
    let files = Files::file(&ini)?;
    Some(from_ini(&super::text(files.first()?)))
}

fn from_ini(text: &str) -> (Vec<(String, Fields)>, bool) {
    let sections = ini(text);
    let master = (sections.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case(r"Configuration\Security"))
        .and_then(|(_, lines)| get(lines, "UseMasterPassword"))
        == Some("1");
    let sessions = (sections.into_iter())
        .filter_map(|(name, lines)| {
            let session = name.strip_prefix(r"Sessions\")?.to_string();
            let fields = (lines.into_iter())
                .map(|(key, value)| (key.to_lowercase(), value))
                .collect();
            Some((session, fields))
        })
        .collect();
    (sessions, master)
}

pub fn parse(sessions: Vec<(String, Fields)>, master: bool) -> Batch {
    let mut batch = Batch::default();
    for (name, fields) in sessions {
        let field = |key: &str| fields.get(key).map(String::as_str).unwrap_or_default();
        if name == "Default%20Settings" || field("isworkspace") == "1" {
            continue;
        }
        let path = super::percent_decode(&name);
        // 0 SCP、1 SFTP（不行用 SCP）、2 SFTP；5 以后是 FTP、WebDAV、S3
        let ssh = field("fsprotocol")
            .parse::<u32>()
            .map_or(true, |protocol| protocol <= 2);
        let (host, user) = (field("hostname"), field("username"));
        let target = target_of(host, user, field("portnumber").parse().ok());
        let Some(target) = target.filter(|_| ssh) else {
            batch.skipped += 1;
            continue;
        };
        let password = (!master && !field("password").is_empty())
            .then(|| decrypt(field("password"), user, host))
            .flatten();
        // 经 SSH 隧道
        let jump = (field("tunnel") == "1")
            .then(|| {
                let port = field("tunnelportnumber").parse().ok();
                target_of(field("tunnelhostname"), field("tunnelusername"), port)
            })
            .flatten();
        let mut groups: Vec<String> = path.split('/').map(str::to_string).collect();
        let name = groups.pop().unwrap_or_default();
        groups.retain(|group| !group.is_empty());
        batch.items.push(Candidate {
            name,
            destination: target,
            groups,
            password_auth: password.is_some(),
            has_password: password.is_some(),
            password,
            key: super::key_file(&super::percent_decode(field("publickeyfile"))),
            jump,
            on: true,
            ..Candidate::default()
        });
    }
    batch
}

const MAGIC: u8 = 0xA3;
const FLAG: u8 = 0xFF;

/// 解密码：十六进制，每个字节异或 0xA3 再取反；带标记的在前面多存了「用户名 + 地址」。
pub fn decrypt(text: &str, user: &str, host: &str) -> Option<String> {
    let bytes: Vec<u8> = super::crypto::hex(text)?
        .into_iter()
        .map(|byte| !(byte ^ MAGIC))
        .collect();
    let mut at = 0;
    let mut next = || {
        let byte = bytes.get(at).copied();
        at += 1;
        byte
    };
    let flag = next()?;
    let len = match flag {
        FLAG => {
            next()?;
            next()? as usize
        }
        len => len as usize,
    };
    let skip = next()? as usize;
    let start = at + skip;
    let plain = bytes.get(start..start + len)?;
    let plain = String::from_utf8_lossy(plain).into_owned();
    match flag {
        FLAG => plain
            .strip_prefix(&format!("{user}{host}"))
            .map(str::to_string),
        _ => Some(plain),
    }
}

/// 测试里造密码用。
#[cfg(test)]
pub fn encrypt(plain: &str, user: &str, host: &str) -> String {
    let body = format!("{user}{host}{plain}");
    let mut bytes = vec![FLAG, 0, body.len() as u8, 0];
    bytes.extend_from_slice(body.as_bytes());
    bytes
        .iter()
        .map(|byte| format!("{:02X}", !byte ^ MAGIC))
        .collect()
}
