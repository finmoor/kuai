//! 添加手机（管理此主机 › 手机）用的：临时密钥写成 OpenSSH 格式、二维码。
//!
//! 电脑版用本机的 `ssh-keygen` 生成临时密钥；网页里没有它，由浏览器（WebCrypto）生成 ed25519 的一对，
//! 这里写成 `ssh-keygen` 那样的私钥文件和一行公钥（同 [`fr_core::pair`] 的约定：私钥收进二维码）。

use fr_core::pair::{Qr, compact_private_key};

/// OpenSSH 私钥文件里的一段：长度（4 字节、大端）加内容。
fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for at in 0..4 {
            match at <= chunk.len() {
                true => out.push(TABLE[(n >> (18 - 6 * at) & 63) as usize] as char),
                false => out.push('='),
            }
        }
    }
    out
}

/// ed25519 的一对（`seed` 是私钥的 32 字节，`public` 是公钥的 32 字节）写成 OpenSSH 格式：私钥文件
/// （不加密）和一行公钥（`ssh-ed25519 … 注释`）。`check` 是私钥那一段开头的校验数（随机的）。
pub fn openssh_ed25519(
    seed: &[u8; 32],
    public: &[u8; 32],
    check: u32,
    comment: &str,
) -> (String, String) {
    const KIND: &[u8] = b"ssh-ed25519";
    let mut blob = Vec::new();
    put(&mut blob, KIND);
    put(&mut blob, public);
    let mut secret = Vec::new();
    secret.extend_from_slice(&check.to_be_bytes());
    secret.extend_from_slice(&check.to_be_bytes());
    put(&mut secret, KIND);
    put(&mut secret, public);
    let mut pair = seed.to_vec();
    pair.extend_from_slice(public);
    put(&mut secret, &pair);
    put(&mut secret, comment.as_bytes());
    // 不加密时按 8 字节对齐，补 1、2、3……
    let mut pad = 1u8;
    while secret.len() % 8 != 0 {
        secret.push(pad);
        pad += 1;
    }
    let mut file = b"openssh-key-v1\0".to_vec();
    put(&mut file, b"none");
    put(&mut file, b"none");
    put(&mut file, b"");
    file.extend_from_slice(&1u32.to_be_bytes());
    put(&mut file, &blob);
    put(&mut file, &secret);
    let mut private = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    let text = base64(&file);
    for line in text.as_bytes().chunks(70) {
        private.push_str(&String::from_utf8_lossy(line));
        private.push('\n');
    }
    private.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    (private, format!("ssh-ed25519 {} {comment}", base64(&blob)))
}

/// 临时密钥（网页给的 `seed`、`public`、`check`）：二维码里的私钥（[`compact_private_key`]）和一行公钥。
pub fn temp_key(seed: &[u8], public: &[u8], check: u32) -> Option<(String, String)> {
    let (seed, public) = (seed.try_into().ok()?, public.try_into().ok()?);
    let (private, public) = openssh_ed25519(seed, public, check, "kuai-pair");
    Some((compact_private_key(&private), public))
}

/// 配对的二维码：`qr` 是 [`Qr`] 的 JSON（版本由 [`Qr::encode`] 写）。读不懂、太长画不了是 None。
pub fn qr(qr: &str) -> Option<crate::web_access::Qr> {
    let qr: Qr = serde_json::from_str(qr).ok()?;
    crate::web_access::qr(&qr.encode())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 临时密钥_ssh_key_读得懂_公钥对得上() {
        let seed = [7u8; 32];
        let pair = ssh_key::private::Ed25519Keypair::from_seed(&seed);
        let public = pair.public.0;
        let (pem, line) = openssh_ed25519(&seed, &public, 0x1234_5678, "kuai-pair");
        let key = ssh_key::PrivateKey::from_openssh(&pem).unwrap();
        assert_eq!(key.comment().as_bytes(), b"kuai-pair");
        assert_eq!(key.key_data().ed25519().unwrap().private.to_bytes(), seed);
        assert_eq!(key.public_key().to_openssh().unwrap(), line);
        // 收进二维码再还原，一字不差
        let qr = Qr {
            k: compact_private_key(&pem),
            ..Qr::default()
        };
        assert_eq!(qr.private_key(), pem);
    }

    #[test]
    fn base64_补齐() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }
}
