//! 手机登录用的密钥（[`Keys`]）：安卓密钥库里的 P-256（[`KeySigner`]，私钥导不出来，签名交给密钥库），
//! 调试版从文件导入的（OpenSSH 格式）。登录时依次试。

use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, bail};
use russh::keys::ssh_key::public::{EcdsaPublicKey, KeyData};
use russh::keys::{HashAlg, PrivateKey, PublicKey};

use crate::app::CoreError;

/// 安卓密钥库里的密钥（界面实现）。在 Rust 的线程上调用。
#[uniffi::export(with_foreign)]
pub trait KeySigner: Send + Sync {
    /// 公钥：未压缩的点（`04` 加 X、Y，65 字节）。还没有就生成
    fn public_point(&self) -> Result<Vec<u8>, CoreError>;
    /// 用 SHA256withECDSA 签 `data`，返回 DER 编码的签名
    fn sign(&self, data: Vec<u8>) -> Result<Vec<u8>, CoreError>;
}

/// 一把能登录的密钥。
#[derive(Clone)]
pub enum Identity {
    /// 调试版导入的私钥文件
    File(Arc<PrivateKey>),
    /// 密钥库里的
    Store {
        public: PublicKey,
        signer: Arc<dyn KeySigner>,
    },
}

/// 依次试的几把密钥。
#[derive(Clone, Default)]
pub struct Keys(pub Arc<Vec<Identity>>);

impl Keys {
    pub fn new(identities: Vec<Identity>) -> Keys {
        Keys(Arc::new(identities))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// 密钥库那把的公钥。
pub fn store_public(signer: &dyn KeySigner) -> Result<PublicKey> {
    let point = signer.public_point().map_err(|err| anyhow!("{err}"))?;
    let ecdsa = EcdsaPublicKey::from_sec1_bytes(&point).context("密钥库的公钥格式不对")?;
    if !matches!(ecdsa, EcdsaPublicKey::NistP256(_)) {
        bail!("密钥库的公钥不是 P-256");
    }
    Ok(PublicKey::new(KeyData::Ecdsa(ecdsa), ""))
}

/// 公钥写成 OpenSSH 的一行（不带注释）。
pub fn openssh_line(key: &PublicKey) -> String {
    key.to_openssh()
        .map(|line| line.trim().to_string())
        .unwrap_or_default()
}

/// 交给 russh 的签名器：签名交给密钥库，DER 换成 SSH 的写法。
pub struct StoreSigner {
    pub signer: Arc<dyn KeySigner>,
}

impl russh::Signer for StoreSigner {
    type Error = russh::AgentAuthError;

    #[allow(clippy::manual_async_fn)]
    fn auth_sign(
        &mut self,
        _key: &russh::keys::agent::AgentIdentity,
        _hash_alg: Option<HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let signer = self.signer.clone();
        async move {
            let data = to_sign.clone();
            // 密钥库签名会阻塞一会儿（硬件里做），不占运行时的线程
            let der = tokio::task::spawn_blocking(move || signer.sign(data))
                .await
                .map_err(|_| russh::keys::Error::AgentFailure)?
                .map_err(|err| {
                    log::warn!("Keystore signing failed: {err}");
                    russh::keys::Error::AgentFailure
                })?;
            let blob = ssh_signature(&der).ok_or(russh::keys::Error::AgentFailure)?;
            to_sign.extend_from_slice(&blob);
            Ok(to_sign)
        }
    }
}

/// DER 的 ECDSA 签名（`SEQUENCE { INTEGER r, INTEGER s }`）换成 SSH 登录请求里的签名：
/// `uint32 长度 + string "ecdsa-sha2-nistp256" + string (mpint r + mpint s)`。
pub fn ssh_signature(der: &[u8]) -> Option<Vec<u8>> {
    let (r, s) = der_rs(der)?;
    let mut inner = Vec::new();
    put_mpint(&mut inner, r);
    put_mpint(&mut inner, s);
    let mut sig = Vec::new();
    put_string(&mut sig, b"ecdsa-sha2-nistp256");
    put_string(&mut sig, &inner);
    let mut out = Vec::new();
    put_string(&mut out, &sig);
    Some(out)
}

fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// 正整数写成 SSH 的 mpint：去掉开头的 0，最高位是 1 的前面补一个 0。
fn put_mpint(out: &mut Vec<u8>, number: &[u8]) {
    let start = number.iter().position(|b| *b != 0).unwrap_or(number.len());
    let digits = &number[start..];
    let pad = digits.first().is_some_and(|b| b & 0x80 != 0);
    let len = digits.len() + usize::from(pad);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    if pad {
        out.push(0);
    }
    out.extend_from_slice(digits);
}

/// 读 DER 的 `SEQUENCE { INTEGER, INTEGER }`。
fn der_rs(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (tag, body, rest) = der_item(der)?;
    if tag != 0x30 || !rest.is_empty() {
        return None;
    }
    let (tag_r, r, rest) = der_item(body)?;
    let (tag_s, s, rest) = der_item(rest)?;
    (tag_r == 2 && tag_s == 2 && rest.is_empty()).then_some((r, s))
}

/// 一项 DER：标签、内容、后面剩下的。
fn der_item(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = bytes.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = match first {
        0..=0x7f => (usize::from(first), rest),
        0x81 => {
            let (&len, rest) = rest.split_first()?;
            (usize::from(len), rest)
        }
        0x82 => {
            let len = usize::from(*rest.first()?) << 8 | usize::from(*rest.get(1)?);
            (len, &rest[2..])
        }
        _ => return None,
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_签名换成_ssh_的写法() {
        // r 最高位是 1（补 0），s 开头有多余的 0（去掉）
        let der = [
            0x30, 0x0b, 0x02, 0x03, 0x00, 0x81, 0x02, 0x02, 0x04, 0x00, 0x00, 0x00, 0x05,
        ];
        let blob = ssh_signature(&der).unwrap();
        let mut want = Vec::new();
        let mut sig = Vec::new();
        put_string(&mut sig, b"ecdsa-sha2-nistp256");
        put_string(&mut sig, &[0, 0, 0, 3, 0x00, 0x81, 0x02, 0, 0, 0, 1, 0x05]);
        put_string(&mut want, &sig);
        assert_eq!(blob, want);
        assert!(ssh_signature(&[0x30, 0x02, 0x05, 0x00]).is_none());
    }
}
