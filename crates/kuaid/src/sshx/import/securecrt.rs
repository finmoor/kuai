//! SecureCRT：会话是配置文件夹 `Sessions` 里的 `.ini`（`S:"Hostname"=…`、`D:"[SSH2] Port"=0016`），
//! 文件夹即分组。配置文件夹记在注册表（`HKCU\Software\VanDyke\SecureCRT` 的 `Config Path`），默认
//! `%APPDATA%\VanDyke\Config`。密码三种写法：`Password V2=02:`（AES，密钥是配置口令的 SHA-256）、
//! `03:`（bcrypt_pbkdf 派生）、旧的 `Password=u…`（两层 Blowfish）。设了配置口令的解不出。

use std::path::PathBuf;

use fr_core::ssh_import::{Batch, Candidate, target_of};

use super::{Files, crypto};

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let owned;
    let files = match files {
        Some(files) => files,
        None => {
            owned = locate()?;
            &owned
        }
    };
    Some(parse(files))
}

fn locate() -> Option<Files> {
    #[cfg(windows)]
    let configured = super::registry::Key::user(r"Software\VanDyke\SecureCRT").and_then(|key| {
        (key.values().into_iter())
            .find(|(name, _)| name.eq_ignore_ascii_case("Config Path"))
            .map(|(_, value)| PathBuf::from(value.text()))
    });
    #[cfg(not(windows))]
    let configured: Option<PathBuf> = None;
    let dirs = [
        configured,
        super::env_dir("APPDATA").map(|dir| dir.join("VanDyke").join("Config")),
        Some(
            super::home()
                .join(".vandyke")
                .join("SecureCRT")
                .join("Config"),
        ),
    ];
    (dirs.into_iter().flatten())
        .find_map(|dir| Files::dir(&dir.join("Sessions"), |name| name.ends_with(".ini")))
}

pub fn parse(files: &Files) -> Batch {
    let mut batch = Batch::default();
    for (path, data) in files.ending(".ini") {
        let name = super::stem(path);
        // 文件夹的设置、默认会话
        if name == "__FolderData__" || (name == "Default" && !path.contains('/')) {
            continue;
        }
        let text = super::text(data);
        let field = |key: &str| {
            text.lines().find_map(|line| {
                let (head, value) = line.split_once('=')?;
                let (_, quoted) = head.split_once(':')?;
                (quoted.trim_matches('"').eq_ignore_ascii_case(key))
                    .then(|| value.trim().to_string())
            })
        };
        let protocol = field("Protocol Name").unwrap_or_default();
        let port = (field("[SSH2] Port"))
            .and_then(|hex| u32::from_str_radix(&hex, 16).ok())
            .and_then(|port| u16::try_from(port).ok());
        let user = field("Username").unwrap_or_default();
        let target = target_of(&field("Hostname").unwrap_or_default(), &user, port);
        let Some(target) = target.filter(|_| protocol.to_uppercase().starts_with("SSH")) else {
            batch.skipped += 1;
            continue;
        };
        let password = match field("Password V2") {
            Some(v2) if !v2.is_empty() => decrypt_v2(&v2, ""),
            _ => field("Password").and_then(|v1| decrypt_v1(&v1)),
        };
        // 私钥：写的可能是公钥（.pub）、带 `::rawkey` 之类的后缀
        let identity = field("Identity Filename V2").or_else(|| field("Identity Filename"));
        let key = identity.and_then(|file| {
            let file = file.split("::").next().unwrap_or_default();
            super::key_file(file.strip_suffix(".pub").unwrap_or(file))
        });
        batch.items.push(Candidate {
            name,
            destination: target,
            groups: super::folders(path),
            password_auth: password.is_some(),
            has_password: password.is_some(),
            password,
            key,
            on: true,
            ..Candidate::default()
        });
    }
    batch
}

/// `02:十六进制`、`03:十六进制`（配置口令 `passphrase`，没设的是空的）。
pub fn decrypt_v2(text: &str, passphrase: &str) -> Option<String> {
    let (prefix, hex) = text.split_once(':')?;
    let data = crypto::hex(hex)?;
    let plain = match prefix {
        "02" => crypto::aes256_cbc(&crypto::sha256(passphrase.as_bytes()), &[0; 16], &data)?,
        "03" => {
            let (salt, body) = (data.get(..16)?, data.get(16..)?);
            let mut derived = [0u8; 48];
            crypto::bcrypt_pbkdf(passphrase.as_bytes(), salt, 16, &mut derived);
            crypto::aes256_cbc(&derived[..32], &derived[32..], body)?
        }
        _ => return None,
    };
    // 长度（4 字节小端）、明文、明文的 SHA-256
    let len = u32::from_le_bytes(plain.get(..4)?.try_into().ok()?) as usize;
    let body = plain.get(4..4 + len)?;
    let sum = plain.get(4 + len..4 + len + 32)?;
    (crypto::sha256(body) == sum)
        .then(|| String::from_utf8(body.to_vec()).ok())
        .flatten()
}

/// 旧的 `u十六进制`：两层 Blowfish-CBC，明文是 UTF-16LE。
pub fn decrypt_v1(text: &str) -> Option<String> {
    const KEY1: [u8; 16] = [
        0x24, 0xA6, 0x3D, 0xDE, 0x5B, 0xD3, 0xB3, 0x82, 0x9C, 0x7E, 0x06, 0xF4, 0x08, 0x16, 0xAA,
        0x07,
    ];
    const KEY2: [u8; 16] = [
        0x5F, 0xB0, 0x45, 0xA2, 0x94, 0x17, 0xD9, 0x16, 0xC6, 0xC6, 0xA2, 0xFF, 0x06, 0x41, 0x82,
        0xB7,
    ];
    let data = crypto::hex(text.trim().strip_prefix('u')?)?;
    let outer = crypto::blowfish_cbc(&KEY1, &[0; 8], &data)?;
    let inner = crypto::blowfish_cbc(&KEY2, &[0; 8], outer.get(4..outer.len().checked_sub(4)?)?)?;
    let units: Vec<u16> = (inner.chunks_exact(2))
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16(&units)
        .ok()
        .filter(|plain| !plain.is_empty())
}

/// 测试里造 `02:` 的密码。
#[cfg(test)]
pub fn encrypt_v2(plain: &str) -> String {
    use aes::cipher::{BlockCipherEncrypt, KeyInit};
    let mut data = (plain.len() as u32).to_le_bytes().to_vec();
    data.extend_from_slice(plain.as_bytes());
    data.extend_from_slice(&crypto::sha256(plain.as_bytes()));
    data.resize(data.len().div_ceil(16) * 16, 0);
    let cipher = aes::Aes256::new_from_slice(&crypto::sha256(b"")).unwrap();
    let mut prev = [0u8; 16];
    let mut out = String::new();
    for chunk in data.chunks(16) {
        let mut block = aes::Block::default();
        for (at, byte) in block.iter_mut().enumerate() {
            *byte = chunk[at] ^ prev[at];
        }
        cipher.encrypt_block(&mut block);
        prev.copy_from_slice(&block);
        out.extend(block.iter().map(|byte| format!("{byte:02x}")));
    }
    format!("02:{out}")
}
