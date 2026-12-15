//! 解别的程序存的密码要用的几样：RC4、Java 的 `Random`、bcrypt_pbkdf、分组密码的 CBC / ECB 解密。

use aes::cipher::{Block, BlockCipherDecrypt, KeyInit};
use sha2::{Digest as _, Sha256, Sha512};

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn md5(data: &[u8]) -> [u8; 16] {
    use md5::Digest as _;
    md5::Md5::digest(data).into()
}

/// 十六进制（大小写都认）；写得不对是 None。
pub fn hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// RC4（加解密一样）。
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    (data.iter())
        .map(|byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[i as usize]);
            s.swap(i as usize, j as usize);
            byte ^ s[s[i as usize].wrapping_add(s[j as usize]) as usize]
        })
        .collect()
}

/// 分组密码的 CBC 解密，不去填充。长度不是整块是 None。
pub fn cbc<C: BlockCipherDecrypt>(cipher: &C, iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let size = C::block_size();
    if data.is_empty() || !data.len().is_multiple_of(size) || iv.len() != size {
        return None;
    }
    let (mut prev, mut out) = (iv, Vec::with_capacity(data.len()));
    for chunk in data.chunks(size) {
        let mut block = Block::<C>::try_from(chunk).ok()?;
        cipher.decrypt_block(&mut block);
        out.extend(block.iter().zip(prev).map(|(a, b)| a ^ b));
        prev = chunk;
    }
    Some(out)
}

/// DES/ECB/PKCS5Padding 解密（Java 的 `Cipher.getInstance("DES")`）；填充不对是 None。
pub fn des_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = des::Des::new_from_slice(key.get(..8)?).ok()?;
    if data.is_empty() || !data.len().is_multiple_of(8) {
        return None;
    }
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(8) {
        let mut block = Block::<des::Des>::try_from(chunk).ok()?;
        cipher.decrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    let pad = *out.last()? as usize;
    if !(1..=8).contains(&pad) || !out[out.len() - pad..].iter().all(|b| *b as usize == pad) {
        return None;
    }
    out.truncate(out.len() - pad);
    Some(out)
}

/// Blowfish/CBC 解密。
pub fn blowfish_cbc(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = <blowfish::Blowfish>::new_from_slice(key).ok()?;
    cbc(&cipher, iv, data)
}

/// AES-256/CBC 解密。
pub fn aes256_cbc(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = aes::Aes256::new_from_slice(key).ok()?;
    cbc(&cipher, iv, data)
}

/// OpenSSH 的 bcrypt_pbkdf。口令可以是空的（先过 SHA-512，交给 Blowfish 的不会是空的）。
pub fn bcrypt_pbkdf(pass: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) {
    const BLOCK: usize = 32;
    let stride = out.len().div_ceil(BLOCK);
    let amount = out.len().div_ceil(stride);
    let pass: [u8; 64] = Sha512::digest(pass).into();
    let mut left = out.len();
    let mut count = 1u32;
    while left > 0 {
        let mut salted = salt.to_vec();
        salted.extend_from_slice(&count.to_be_bytes());
        let mut tmp = bhash(&pass, &Sha512::digest(&salted).into());
        let mut acc = tmp;
        for _ in 1..rounds {
            tmp = bhash(&pass, &Sha512::digest(tmp).into());
            for (a, t) in acc.iter_mut().zip(tmp) {
                *a ^= t;
            }
        }
        let mut taken = 0;
        for (i, byte) in acc.iter().take(amount.min(left)).enumerate() {
            let at = i * stride + (count as usize - 1);
            if at >= out.len() {
                break;
            }
            out[at] = *byte;
            taken += 1;
        }
        if taken == 0 {
            break;
        }
        left -= taken;
        count += 1;
    }
}

fn bhash(pass: &[u8; 64], salt: &[u8; 64]) -> [u8; 32] {
    let mut fish = blowfish::Blowfish::bc_init_state();
    fish.salted_expand_key(salt, pass);
    for _ in 0..64 {
        fish.bc_expand_key(salt);
        fish.bc_expand_key(pass);
    }
    let seed = b"OxychromaticBlowfishSwatDynamite";
    let mut words: [u32; 8] =
        std::array::from_fn(|i| u32::from_be_bytes(seed[i * 4..i * 4 + 4].try_into().unwrap()));
    for _ in 0..64 {
        for i in (0..8).step_by(2) {
            let [l, r] = fish.bc_encrypt([words[i], words[i + 1]]);
            (words[i], words[i + 1]) = (l, r);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in words.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// Java 的 `java.util.Random`（FinalShell 拿它派生密钥）。
pub struct JavaRandom(u64);

impl JavaRandom {
    const MUL: u64 = 0x5DEECE66D;
    const MASK: u64 = (1 << 48) - 1;

    pub fn new(seed: i64) -> Self {
        JavaRandom((seed as u64 ^ Self::MUL) & Self::MASK)
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(Self::MUL).wrapping_add(0xB)) & Self::MASK;
        (self.0 >> (48 - bits)) as i64 as i32
    }

    /// `nextInt(bound)`，`bound` 大于 0。
    pub fn next_int(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    pub fn next_long(&mut self) -> i64 {
        let high = self.next(32) as i64;
        let low = self.next(32) as i64;
        (high << 32).wrapping_add(low)
    }
}

/// 一段随机字节。
pub fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{JavaRandom, bcrypt_pbkdf, hex, rc4};

    #[test]
    fn rc4_对得上公开的测试向量() {
        // RFC 6229 之前常用的那组：Key / Plaintext
        assert_eq!(
            rc4(b"Key", b"Plaintext"),
            hex("BBF316E8D940AF0AD3").unwrap()
        );
        assert_eq!(rc4(b"Wiki", b"pedia"), hex("1021BF0420").unwrap());
    }

    #[test]
    fn java_random_和_jdk_的一样() {
        // new Random(42)：nextInt() = -1170105035，nextInt(127) 接着取，nextLong()
        let mut random = JavaRandom::new(42);
        assert_eq!(random.next(32), -1170105035);
        let mut random = JavaRandom::new(42);
        assert_eq!(random.next_int(10), 0);
        assert_eq!(random.next_int(10), 3);
        let mut random = JavaRandom::new(0);
        assert_eq!(random.next_long(), -4962768465676381896);
    }

    #[test]
    fn bcrypt_pbkdf_和_openssh_的一样() {
        // OpenSSH regress 里的向量（bcrypt-pbkdf crate 的测试同一组）
        let mut out = [0u8; 32];
        bcrypt_pbkdf(b"password", b"salt", 4, &mut out);
        assert_eq!(
            out.to_vec(),
            hex("5bbf0cc293587f1c3635555c27796598d47e579071bf427e9d8fbe842aba34d9").unwrap()
        );
        let mut short = [0u8; 16];
        bcrypt_pbkdf(b"password", &[0], 4, &mut short);
        assert_eq!(
            short.to_vec(),
            hex("c12b566235eee04c212598970a579a67").unwrap()
        );
        // 空口令照样派生（OpenSSH 的实现拒绝，SecureCRT 没设配置口令时要用）
        let mut empty = [0u8; 48];
        bcrypt_pbkdf(b"", &[7u8; 16], 16, &mut empty);
        assert!(empty.iter().any(|byte| *byte != 0));
    }
}
