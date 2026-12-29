//! 这台签名用的密钥：别的主机凭它认一处改动是不是这台改的（[`fr_core::ledger::Seal`]）。
//!
//! 私钥存在 `sync-key.json`，不传出去；公钥写在名单里（[`fr_core::replica::Member::key`]），给人核对的写法见
//! [`fr_core::sync::code`]。

use anyhow::{Result, anyhow};
use fr_core::b64;
use serde::{Deserialize, Serialize};
use signature::{Signer as _, Verifier as _};
use ssh_key::private::Ed25519Keypair;
use ssh_key::public::Ed25519PublicKey;
use ssh_key::{Algorithm, Signature};

use crate::private::Stored;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Kept {
    /// base64
    #[serde(default)]
    seed: String,
}

pub struct Key(Ed25519Keypair);

impl Key {
    /// 读存着的，没有就生成一把。文件一时读不了的报错：另生成一把，各台就不认这台了。
    pub fn open(stored: &mut Stored<Kept>) -> Result<Key> {
        stored.ready()?;
        let seed = b64::decode(&stored.get().seed).and_then(|seed| seed.try_into().ok());
        if let Some(seed) = seed {
            return Ok(Key(Ed25519Keypair::from_seed(&seed)));
        }
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).map_err(|err| anyhow!("{err}"))?;
        stored.change(|kept| kept.seed = b64::encode(&seed))?;
        Ok(Key(Ed25519Keypair::from_seed(&seed)))
    }

    /// base64。
    pub fn public(&self) -> String {
        b64::encode(&self.0.public.0)
    }

    pub fn sign(&self, text: &str) -> String {
        match self.0.try_sign(text.as_bytes()) {
            Ok(signature) => b64::encode(signature.as_bytes()),
            Err(err) => {
                crate::daemon::log(&format!("Sync: signing failed: {err}"));
                String::new()
            }
        }
    }
}

/// `sig` 是 `key`（[`Key::public`]）那一台给 `text` 签的。
pub fn verify(key: &str, text: &str, sig: &str) -> bool {
    let key = b64::decode(key).and_then(|key| <[u8; 32]>::try_from(key).ok());
    let sig = b64::decode(sig).and_then(|sig| Signature::new(Algorithm::Ed25519, sig).ok());
    match (key, sig) {
        (Some(key), Some(sig)) => (Ed25519PublicKey(key).verify(text.as_bytes(), &sig)).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 签了认得出_重开还是那一把_换了内容和密钥的不认() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("sync-key.json");
        let key = Key::open(&mut Stored::open(path.clone())).unwrap();
        let sig = key.sign("改动");
        assert!(verify(&key.public(), "改动", &sig));
        assert!(!verify(&key.public(), "改动 ", &sig));
        for bad in ["", "x", "AAAA"] {
            assert!(!verify(&key.public(), "改动", bad));
            assert!(!verify(bad, "改动", &sig));
        }
        let again = Key::open(&mut Stored::open(path)).unwrap();
        assert_eq!(again.public(), key.public());
        let other = Key::open(&mut Stored::default()).unwrap();
        assert!(!verify(&other.public(), "改动", &sig));
    }
}
