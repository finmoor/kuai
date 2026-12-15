//! PuTTY 的私钥（`.ppk`，第 2、3 版，没设口令的 RSA、Ed25519）转成 OpenSSH 的格式，交给 ssh。

use super::crypto;

pub fn is_ppk(text: &str) -> bool {
    text.trim_start().starts_with("PuTTY-User-Key-File-")
}

/// 转不了（设了口令、别的类型、写得不对）是 None。
pub fn to_openssh(text: &str) -> Option<String> {
    let mut kind = "";
    let (mut comment, mut encryption) = ("", "");
    let (mut public, mut private) = (String::new(), String::new());
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let mut take = |count: &str, out: &mut String| {
            for _ in 0..count.parse::<usize>().unwrap_or(0) {
                out.push_str(lines.next().unwrap_or_default().trim());
            }
        };
        match key.trim() {
            key if key.starts_with("PuTTY-User-Key-File-") => kind = value,
            "Encryption" => encryption = value,
            "Comment" => comment = value,
            "Public-Lines" => take(value, &mut public),
            "Private-Lines" => take(value, &mut private),
            _ => {}
        }
    }
    if encryption != "none" {
        return None;
    }
    let public = fr_core::b64::decode(&public)?;
    let private = fr_core::b64::decode(&private)?;
    let mut pub_reader = Reader(&public);
    if pub_reader.string()? != kind.as_bytes() {
        return None;
    }
    let mut secret = Reader(&private);
    let mut body = Vec::new();
    put_string(&mut body, kind.as_bytes());
    match kind {
        "ssh-ed25519" => {
            let point = pub_reader.string()?;
            let seed = secret.string()?;
            // 是 mpint：去掉前面补的 0，不足 32 字节的前面补 0
            let seed: Vec<u8> = seed.iter().copied().skip_while(|byte| *byte == 0).collect();
            if point.len() != 32 || seed.len() > 32 {
                return None;
            }
            let mut pair = vec![0u8; 32 - seed.len()];
            pair.extend_from_slice(&seed);
            pair.extend_from_slice(point);
            put_string(&mut body, point);
            put_string(&mut body, &pair);
        }
        "ssh-rsa" => {
            let (e, n) = (pub_reader.string()?, pub_reader.string()?);
            let (d, p, q, iqmp) = (
                secret.string()?,
                secret.string()?,
                secret.string()?,
                secret.string()?,
            );
            for part in [n, e, d, iqmp, p, q] {
                put_string(&mut body, part);
            }
        }
        _ => return None,
    }
    put_string(&mut body, comment.as_bytes());
    // 两个一样的校验数，补齐到 8 字节的整数倍
    let check = &crypto::sha256(&public)[..4];
    let mut section = [check, check].concat();
    section.extend_from_slice(&body);
    let mut pad = 1u8;
    while section.len() % 8 != 0 {
        section.push(pad);
        pad += 1;
    }
    let mut out = b"openssh-key-v1\0".to_vec();
    put_string(&mut out, b"none");
    put_string(&mut out, b"none");
    put_string(&mut out, b"");
    out.extend_from_slice(&1u32.to_be_bytes());
    put_string(&mut out, &public);
    put_string(&mut out, &section);
    let encoded = fr_core::b64::encode(&out);
    let mut pem = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in encoded.as_bytes().chunks(70) {
        pem.push_str(std::str::from_utf8(chunk).ok()?);
        pem.push('\n');
    }
    pem.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    Some(pem)
}

fn put_string(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// SSH 线上格式：4 字节长度加内容。
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn string(&mut self) -> Option<&'a [u8]> {
        let len = u32::from_be_bytes(self.0.get(..4)?.try_into().ok()?) as usize;
        let data = self.0.get(4..4 + len)?;
        self.0 = &self.0[4 + len..];
        Some(data)
    }
}
