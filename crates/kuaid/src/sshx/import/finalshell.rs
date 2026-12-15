//! FinalShell：每个连接一个 `conn/<id>_connect_config.json`（安装目录下，Windows 默认
//! `%LOCALAPPDATA%\finalshell`），`parent_id` 指向文件夹（同目录里只有 `id`、`name` 的那些）。密码
//! 用 DES 加密，密钥由密文前 8 个字节经 Java 的 `Random`、MD5 派生。

use std::collections::BTreeMap;

use fr_core::ssh_import::{Batch, Candidate, target_of};
use serde_json::Value;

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
    let dirs = [
        super::env_dir("LOCALAPPDATA").map(|dir| dir.join("finalshell")),
        Some(super::home().join(".finalshell")),
        Some(super::home().join("Library").join("FinalShell")),
    ];
    (dirs.into_iter().flatten())
        .find_map(|dir| Files::dir(&dir.join("conn"), |name| name.ends_with(".json")))
}

pub fn parse(files: &Files) -> Batch {
    let mut conns = Vec::new();
    // 文件夹：id → (名称, 上级)
    let mut folders: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (path, data) in files.ending(".json") {
        let Ok(value) = serde_json::from_str::<Value>(&super::text(data)) else {
            continue;
        };
        let text = |key: &str| value[key].as_str().unwrap_or_default().trim().to_string();
        if value.get("host").is_some() {
            conns.push((path.to_string(), value));
        } else if !text("id").is_empty() && !text("name").is_empty() {
            folders.insert(text("id"), (text("name"), text("parent_id")));
        }
    }
    let groups_of = |parent: &str| {
        let (mut names, mut next) = (Vec::new(), parent.to_string());
        while let Some((name, up)) = folders.get(&next) {
            if names.len() > 16 {
                break;
            }
            names.push(name.clone());
            next = up.clone();
        }
        names.reverse();
        names
    };
    let mut batch = Batch::default();
    for (path, conn) in conns {
        let text = |key: &str| conn[key].as_str().unwrap_or_default().trim().to_string();
        let port = conn["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok());
        // 100、101 是 SSH，110 起是远程桌面
        let ssh = conn["conection_type"]
            .as_u64()
            .is_none_or(|kind| kind < 110);
        let target = target_of(&text("host"), &text("user_name"), port);
        let Some(target) = target.filter(|_| ssh) else {
            batch.skipped += 1;
            continue;
        };
        let password = Some(text("password"))
            .filter(|text| !text.is_empty())
            .and_then(|text| decrypt(&text));
        let name = Some(text("name")).filter(|name| !name.is_empty());
        let groups = match folders.contains_key(&text("parent_id")) {
            true => groups_of(&text("parent_id")),
            false => super::folders(&path),
        };
        batch.items.push(Candidate {
            name: name.unwrap_or_else(|| text("host")),
            destination: target,
            groups,
            password_auth: password.is_some(),
            has_password: password.is_some(),
            password,
            on: true,
            ..Candidate::default()
        });
    }
    batch
}

/// 解密码：base64，前 8 个字节派生密钥，后面是 DES/ECB 的密文。
pub fn decrypt(text: &str) -> Option<String> {
    let data = fr_core::b64::decode(text)?;
    let (head, body) = (data.get(..8)?, data.get(8..)?);
    let key = derive(head)?;
    String::from_utf8(crypto::des_ecb(&key, body)?).ok()
}

/// `ranDomKey(head)`：head 的字节按 Java 的有符号字节算。
fn derive(head: &[u8]) -> Option<[u8; 16]> {
    let signed = |at: usize| head[at] as i8 as i64;
    let bound = crypto::JavaRandom::new(signed(5)).next_int(127);
    if bound == 0 {
        return None;
    }
    let mut random = crypto::JavaRandom::new(3680984568597093857 / bound as i64);
    for _ in 0..signed(0).max(0) {
        random.next_long();
    }
    let mut second = crypto::JavaRandom::new(random.next_long());
    let longs = [
        signed(4),
        second.next_long(),
        signed(7),
        signed(3),
        second.next_long(),
        signed(1),
        random.next_long(),
        signed(2),
    ];
    let bytes: Vec<u8> = longs.iter().flat_map(|long| long.to_be_bytes()).collect();
    Some(crypto::md5(&bytes))
}

/// 测试里造密码用：同样的派生，DES 加密。
#[cfg(test)]
pub fn encrypt(plain: &str, head: [u8; 8]) -> String {
    use aes::cipher::{BlockCipherEncrypt, KeyInit};
    let key = derive(&head).unwrap();
    let cipher = des::Des::new_from_slice(&key[..8]).unwrap();
    let mut data = plain.as_bytes().to_vec();
    let pad = 8 - data.len() % 8;
    data.extend(std::iter::repeat_n(pad as u8, pad));
    let mut out = head.to_vec();
    for chunk in data.chunks(8) {
        let mut block = des::cipher::Block::<des::Des>::try_from(chunk).unwrap();
        cipher.encrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    fr_core::b64::encode(&out)
}
