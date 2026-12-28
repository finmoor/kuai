//! 问一个 SSH 服务是哪台电脑：读问候，再走到它交出主机密钥的那一步（同 `ssh-keyscan`）。不登录，不验签名：
//! 只用来认「经跳板机连到的是不是这台电脑」。

use std::io::{self, Read, Write};

/// 最先的几个字节，不是它的不是 SSH 服务
const HELLO: &[u8] = b"SSH-";
/// 一个包最长多少，再长的不是正经的回答
const PACKET: usize = 64 * 1024;

const KEXINIT: u8 = 20;
const ECDH_INIT: u8 = 30;
const ECDH_REPLY: u8 = 31;
const DISCONNECT: u8 = 1;

const CURVE25519: [&str; 2] = ["curve25519-sha256", "curve25519-sha256@libssh.org"];
const NISTP256: &str = "ecdh-sha2-nistp256";
/// 要哪种主机密钥：两边都照这个顺序要，比的是同一把
const HOST_KEYS: &str = "ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,rsa-sha2-512,rsa-sha2-256,ssh-rsa";
const CIPHERS: &str = "aes128-ctr,aes256-ctr,aes128-gcm@openssh.com,aes256-gcm@openssh.com,chacha20-poly1305@openssh.com,aes128-cbc";
const MACS: &str = "hmac-sha2-256,hmac-sha2-512,hmac-sha2-256-etm@openssh.com,hmac-sha2-512-etm@openssh.com,hmac-sha1";

/// 椭圆曲线上现成的一个点（P-256 的基点）：不算共享密钥，交哪个都行
const P256_POINT: [u8; 65] = [
    0x04, 0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63, 0xa4, 0x40,
    0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1, 0x39, 0x45, 0xd8, 0x98, 0xc2,
    0x96, 0x4f, 0xe3, 0x42, 0xe2, 0xfe, 0x1a, 0x7f, 0x9b, 0x8e, 0xe7, 0xeb, 0x4a, 0x7c, 0x0f, 0x9e,
    0x16, 0x2b, 0xce, 0x33, 0x57, 0x6b, 0x31, 0x5e, 0xce, 0xcb, 0xb6, 0x40, 0x68, 0x37, 0xbf, 0x51,
    0xf5,
];

fn broken(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// 读问候那一行。开头不是 `SSH-` 的是错误。
pub fn greeting(from: &mut impl Read) -> io::Result<()> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.last() != Some(&b'\n') {
        from.read_exact(&mut byte)?;
        line.push(byte[0]);
        let head = line.len().min(HELLO.len());
        if line[..head] != HELLO[..head] || line.len() > 255 {
            return Err(broken("not an ssh server"));
        }
    }
    Ok(())
}

/// [`greeting`] 以后接着问主机密钥（base64）。商量不出两边都会的算法的是 None。
pub fn host_key(from: &mut impl Read, to: &mut impl Write) -> io::Result<Option<String>> {
    to.write_all(b"SSH-2.0-Kuai\r\n")?;
    let kex = format!("{},{NISTP256}", CURVE25519.join(","));
    let mut hello = vec![KEXINIT];
    hello.extend_from_slice(&[0u8; 16]);
    for list in [
        kex.as_str(),
        HOST_KEYS,
        CIPHERS,
        CIPHERS,
        MACS,
        MACS,
        "none",
        "none",
        "",
        "",
    ] {
        put(&mut hello, list.as_bytes());
    }
    hello.extend_from_slice(&[0u8; 5]);
    send(to, &hello)?;
    // 它会的里面，照我们的顺序第一个两边都有的
    let theirs = wait_for(from, KEXINIT)?;
    let mut rest = theirs.get(17..).ok_or_else(|| broken("short packet"))?;
    let offered = String::from_utf8_lossy(take(&mut rest)?).to_string();
    let Some(picked) = kex
        .split(',')
        .find(|ours| offered.split(',').any(|theirs| theirs == *ours))
    else {
        return Ok(None);
    };
    let mut ask = vec![ECDH_INIT];
    match picked == NISTP256 {
        true => put(&mut ask, &P256_POINT),
        // X25519 的基点
        false => put(
            &mut ask,
            &std::array::from_fn::<u8, 32, _>(|ix| if ix == 0 { 9 } else { 0 }),
        ),
    }
    send(to, &ask)?;
    let reply = wait_for(from, ECDH_REPLY)?;
    let mut rest = &reply[1..];
    Ok(Some(crate::b64::encode(take(&mut rest)?)))
}

fn put(into: &mut Vec<u8>, bytes: &[u8]) {
    into.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    into.extend_from_slice(bytes);
}

/// 一段带长度的字节。
fn take<'a>(from: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let short = || broken("short packet");
    let (len, rest) = from.split_at_checked(4).ok_or_else(short)?;
    let len = u32::from_be_bytes(len.try_into().map_err(|_| short())?) as usize;
    let (body, rest) = rest.split_at_checked(len).ok_or_else(short)?;
    *from = rest;
    Ok(body)
}

/// 发一个包（还没换密钥：不加密，凑成 8 的倍数，至少垫 4 个字节）。
fn send(to: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    let mut padding = 8 - (payload.len() + 5) % 8;
    if padding < 4 {
        padding += 8;
    }
    let mut packet = Vec::with_capacity(payload.len() + padding + 5);
    packet.extend_from_slice(&((payload.len() + padding + 1) as u32).to_be_bytes());
    packet.push(padding as u8);
    packet.extend_from_slice(payload);
    packet.resize(packet.len() + padding, 0);
    to.write_all(&packet)?;
    to.flush()
}

/// 读到 `kind` 那种包为止（前面夹着的提示不管）。
fn wait_for(from: &mut impl Read, kind: u8) -> io::Result<Vec<u8>> {
    for _ in 0..16 {
        let mut len = [0u8; 4];
        from.read_exact(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(2..=PACKET).contains(&len) {
            return Err(broken("bad packet"));
        }
        let mut packet = vec![0u8; len];
        from.read_exact(&mut packet)?;
        let end = len
            .checked_sub(packet[0] as usize)
            .filter(|end| *end > 1)
            .ok_or_else(|| broken("bad packet"))?;
        match packet[1] {
            got if got == kind => return Ok(packet[1..end].to_vec()),
            DISCONNECT => return Err(broken("disconnected")),
            _ => {}
        }
    }
    Err(broken("unexpected packets"))
}

/// 直接连 `address`（`主机:端口`）问，最多等 `limit` 的两倍。连不上、不是 SSH 的是错误；问不出主机密钥的是 None。
#[cfg(any(unix, windows))]
pub fn ask(
    address: &std::net::SocketAddr,
    limit: std::time::Duration,
) -> io::Result<Option<String>> {
    let mut stream =
        crate::socket::Socket::from(std::net::TcpStream::connect_timeout(address, limit)?);
    stream.set_read_timeout(Some(limit))?;
    stream.set_write_timeout(Some(limit))?;
    greeting(&mut stream)?;
    let mut write = stream.clone();
    Ok(host_key(&mut stream, &mut write).unwrap_or(None))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 假的 SSH 服务要说的话：问候、算法、（夹一个提示）、主机密钥。
    fn server(kex: &str, key: &[u8]) -> Vec<u8> {
        let mut said = b"SSH-2.0-Test\r\n".to_vec();
        let mut hello = vec![KEXINIT];
        hello.extend_from_slice(&[7u8; 16]);
        put(&mut hello, kex.as_bytes());
        put(&mut hello, b"ssh-ed25519");
        send(&mut said, &hello).unwrap();
        send(&mut said, &[2, 0, 0, 0, 0]).unwrap();
        let mut reply = vec![ECDH_REPLY];
        put(&mut reply, key);
        put(&mut reply, b"point");
        send(&mut said, &reply).unwrap();
        said
    }

    #[test]
    fn 问出主机密钥() {
        for kex in ["mlkem768x25519-sha256,curve25519-sha256", NISTP256] {
            let said = server(kex, b"the key");
            let mut from = said.as_slice();
            greeting(&mut from).unwrap();
            let mut sent = Vec::new();
            let key = host_key(&mut from, &mut sent).unwrap();
            assert_eq!(key, Some(crate::b64::encode(b"the key")), "{kex}");
            // 发出去的包都是 8 的倍数
            let packets = &sent[b"SSH-2.0-Kuai\r\n".len()..];
            assert_eq!(packets.len() % 8, 0, "{kex}");
        }
    }

    #[test]
    fn 算法商量不出来的不知道_不是_ssh_的是错误() {
        let said = server("diffie-hellman-group14-sha256", b"the key");
        let mut from = said.as_slice();
        greeting(&mut from).unwrap();
        assert_eq!(host_key(&mut from, &mut Vec::new()).unwrap(), None);
        assert!(greeting(&mut b"HTTP/1.1 400\r\n".as_slice()).is_err());
        assert!(greeting(&mut b"SSH".as_slice()).is_err());
        // 说到一半断了
        assert!(host_key(&mut b"\0\0\x01".as_slice(), &mut Vec::new()).is_err());
    }
}
