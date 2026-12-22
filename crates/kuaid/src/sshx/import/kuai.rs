//! Kuai 文件：导出的主机、分组、快捷命令、端口转发、密码、私钥（JSON）。带密码、私钥的须加密：口令经
//! Argon2id 派生密钥，AES-256-GCM 加密。

use std::collections::BTreeMap;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead as _, KeyInit as _, Nonce};
use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::ssh_import::{Batch, Candidate, GroupProps, ImportForward, ImportKey, path_of};
use fr_core::store::{Forward, Group, Host, Key, Snippet};
use serde::{Deserialize, Serialize};

use super::crypto;

/// 文件最外层：没加密的内容直接放 `content`，加密的放 `data`。
#[derive(Serialize, Deserialize)]
struct Envelope {
    kuai: String,
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cipher: Option<Cipher>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<Content>,
}

/// 加密的参数。
#[derive(Serialize, Deserialize)]
struct Cipher {
    /// `argon2id`
    kdf: String,
    /// 内存（KiB）、迭代次数、并行数
    memory: u32,
    iterations: u32,
    parallelism: u32,
    salt: String,
    /// `aes-256-gcm`
    aead: String,
    nonce: String,
}

/// 文件里的内容：各项的 id 照导出时的，互相引用。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Content {
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<Forward>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<KeyEntry>,
    /// 密码（私钥口令），按主机 id
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passwords: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyEntry {
    pub key: Key,
    pub private: String,
}

const KIND: &str = "ssh";
const VERSION: u32 = 1;
/// 派生密钥：64 MiB、3 次
const MEMORY: u32 = 64 * 1024;
const ITERATIONS: u32 = 3;

/// 写成文件。`passphrase` 给了就加密。
pub fn seal(content: &Content, passphrase: Option<&str>) -> Result<String> {
    seal_with(content, passphrase, MEMORY, ITERATIONS)
}

fn seal_with(
    content: &Content,
    passphrase: Option<&str>,
    memory: u32,
    iterations: u32,
) -> Result<String> {
    let mut envelope = Envelope {
        kuai: KIND.into(),
        version: VERSION,
        cipher: None,
        data: None,
        content: None,
    };
    match passphrase {
        None => envelope.content = Some(content.clone()),
        Some(passphrase) => {
            let (salt, nonce) = (crypto::random::<16>()?, crypto::random::<12>()?);
            let key = derive(passphrase, &salt, memory, iterations, 1)?;
            let plain = serde_json::to_vec(content)?;
            let sealed = (Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow::anyhow!("key")))?
                .encrypt(&Nonce::<Aes256Gcm>::from(nonce), plain.as_slice())
                .map_err(|_| anyhow::anyhow!(tr("加密失败")))?;
            envelope.cipher = Some(Cipher {
                kdf: "argon2id".into(),
                memory,
                iterations,
                parallelism: 1,
                salt: fr_core::b64::encode(&salt),
                aead: "aes-256-gcm".into(),
                nonce: fr_core::b64::encode(&nonce),
            });
            envelope.data = Some(fr_core::b64::encode(&sealed));
        }
    }
    Ok(serde_json::to_string_pretty(&envelope)? + "\n")
}

fn derive(
    passphrase: &str,
    salt: &[u8],
    memory: u32,
    iterations: u32,
    lanes: u32,
) -> Result<[u8; 32]> {
    let params = argon2::Params::new(memory, iterations, lanes, Some(32))
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = [0u8; 32];
    argon
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(key)
}

/// 读出内容。
pub fn unseal(text: &str, passphrase: &str) -> Result<Content> {
    let envelope: Envelope = serde_json::from_str(text)
        .ok()
        .filter(|envelope: &Envelope| envelope.kuai == KIND)
        .with_context(|| tr("所选文件不是 Kuai 导出的文件"))?;
    if envelope.version > VERSION {
        bail!(tr("文件由更新版本的 Kuai 导出，请先升级"));
    }
    let Some(cipher) = envelope.cipher else {
        return envelope
            .content
            .with_context(|| tr("所选文件不是 Kuai 导出的文件"));
    };
    if passphrase.is_empty() {
        bail!(tr("请输入口令"));
    }
    // 参数不合理的（太耗内存、时间）不算
    let sane = cipher.kdf == "argon2id"
        && cipher.aead == "aes-256-gcm"
        && cipher.memory <= 1 << 20
        && (1..=16).contains(&cipher.iterations)
        && (1..=16).contains(&cipher.parallelism);
    let decode = |text: &str| fr_core::b64::decode(text);
    let (Some(salt), Some(nonce), Some(data)) = (
        decode(&cipher.salt),
        decode(&cipher.nonce).filter(|nonce| nonce.len() == 12),
        envelope.data.as_deref().and_then(decode),
    ) else {
        bail!(tr("文件已损坏"));
    };
    if !sane {
        bail!(tr("文件已损坏"));
    }
    let key = derive(
        passphrase,
        &salt,
        cipher.memory,
        cipher.iterations,
        cipher.parallelism,
    )?;
    let nonce = Nonce::<Aes256Gcm>::try_from(nonce.as_slice())
        .map_err(|_| anyhow::anyhow!(tr("文件已损坏")))?;
    let plain = (Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow::anyhow!("key")))?
        .decrypt(&nonce, data.as_slice())
        .map_err(|_| anyhow::anyhow!(tr("口令不正确")))?;
    serde_json::from_slice(&plain).with_context(|| tr("文件已损坏"))
}

/// 读成候选。
pub fn open(text: &str, passphrase: &str) -> Result<Batch> {
    Ok(to_batch(unseal(text, passphrase)?))
}

fn to_batch(content: Content) -> Batch {
    let key_of = |id: &Option<String>| {
        let entry = content
            .keys
            .iter()
            .find(|entry| Some(&entry.key.id) == id.as_ref())?;
        Some(ImportKey {
            name: entry.key.name.clone(),
            kind: entry.key.kind.clone(),
            fingerprint: entry.key.fingerprint.clone(),
            public: entry.key.public.clone(),
            private: Some(entry.private.clone()),
            ..ImportKey::default()
        })
    };
    let destination_of = |id: &Option<String>| {
        let id = id.as_deref()?;
        content
            .hosts
            .iter()
            .find(|host| host.id == id)
            .map(|host| host.destination.clone())
    };
    let path = |id: &Option<String>| {
        id.as_deref()
            .map(|id| path_of(&content.groups, id))
            .unwrap_or_default()
    };
    let items = (content.hosts.iter())
        .map(|host| {
            let password = content.passwords.get(&host.id).cloned();
            let forwards = (content.forwards.iter())
                .filter(|forward| forward.host == host.id)
                .map(|forward| ImportForward {
                    kind: forward.kind,
                    port: forward.port,
                    target: forward.target.clone(),
                })
                .collect();
            let run = (host.run.as_deref())
                .and_then(|id| content.snippets.iter().find(|snippet| snippet.id == id))
                .cloned();
            Candidate {
                name: host.name.clone(),
                destination: host.destination.clone(),
                connect: host.connect.clone(),
                groups: path(&host.group),
                password_auth: host.password_auth,
                has_password: password.is_some(),
                password,
                key: key_of(&host.key),
                jump: destination_of(&host.jump),
                forwards,
                note: host.note.clone(),
                start_dir: host.start_dir.clone(),
                forward_agent: host.forward_agent,
                route: host.route.clone(),
                run,
                on: true,
                ..Candidate::default()
            }
        })
        .collect();
    let groups = (content.groups.iter())
        .map(|group| GroupProps {
            path: path_of(&content.groups, &group.id),
            color: group.color.clone(),
            user: group.user.clone(),
            key: key_of(&group.key),
            jump: destination_of(&group.jump),
            route: group.route.clone(),
        })
        .collect();
    Batch {
        items,
        groups,
        snippets: content.snippets.clone(),
        ..Batch::default()
    }
}

#[cfg(test)]
pub fn seal_fast(content: &Content, passphrase: Option<&str>) -> Result<String> {
    seal_with(content, passphrase, 64, 1)
}
