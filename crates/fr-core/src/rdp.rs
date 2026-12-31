//! 远程桌面：一台 Windows 主机的开没开、在哪个端口、证书是哪张（`desktop.info`），和去看证书的那几个包。
//!
//! 直接连主机的远程桌面端口时要认得出是不是它：证书多半是自己签的，查不出真假。由那台的 kuaid 看它自己的
//! 证书，经已经核对过的连接报过来（[`DesktopInfo::cert`]），客户端看到的一样才直接连，不然走转发。
//!
//! 看证书不用 TLS 库：握手说自己只会 TLS 1.2，这一版里服务器的证书是明文发的，读到就断开。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// 默认的端口。
pub const PORT: u16 = 3389;

/// `desktop.info` 的结果：答的这台自己的远程桌面。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopInfo {
    /// 开着，连得上
    pub on: bool,
    pub port: u16,
    /// 登录用的账户：kuaid 是以它运行的
    pub user: String,
    /// 证书的 SHA-256（小写十六进制）；没读到的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cert: String,
    /// 它的网卡地址，好的在前
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
}

/// 证书的 SHA-256，写法同 [`DesktopInfo::cert`]。
pub fn fingerprint(certificate: &[u8]) -> String {
    let hash = Sha256::digest(certificate);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 连 `at` 的远程桌面，读它的证书（DER）。连接、每次读写最多等 `wait`。
pub fn certificate(at: &SocketAddr, wait: Duration) -> Result<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(at, wait)?;
    stream.set_read_timeout(Some(wait))?;
    stream.set_write_timeout(Some(wait))?;
    stream.write_all(&REQUEST)?;
    negotiated(&mut stream)?;
    stream.write_all(&hello())?;
    read_certificate(&mut stream)
}

/// X.224 的连接请求：TLS、先验证身份（NLA）的都行。
const REQUEST: [u8; 19] = [3, 0, 0, 19, 14, 0xe0, 0, 0, 0, 0, 0, 1, 0, 8, 0, 3, 0, 0, 0];

/// 读对连接请求的回答：要是答应了 TLS 的。
fn negotiated(from: &mut impl Read) -> Result<()> {
    let mut head = [0; 4];
    from.read_exact(&mut head)?;
    let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
    if head[0] != 3 || !(11..=64).contains(&length) {
        bail!("not a remote desktop service");
    }
    let mut body = vec![0; length - 4];
    from.read_exact(&mut body)?;
    // 长度、0xd0（同意连接）、两个编号、类别，然后是选了哪种加密（2），或者为什么不行（3）
    match (body[1], body.get(7), body.get(11)) {
        (0xd0, Some(2), Some(protocol)) if *protocol != 0 => Ok(()),
        (0xd0, ..) => bail!("the remote desktop service does not use TLS"),
        _ => bail!("not a remote desktop service"),
    }
}

/// 一个 TLS 1.2 的 ClientHello。握手到证书为止，随机数不用真的随机。
fn hello() -> Vec<u8> {
    const SUITES: [u16; 14] = [
        0xc02f, 0xc030, 0xc02b, 0xc02c, 0xc027, 0xc028, 0xc013, 0xc014, 0x009c, 0x009d, 0x003c,
        0x003d, 0x002f, 0x0035,
    ];
    const GROUPS: [u16; 3] = [0x001d, 0x0017, 0x0018];
    const SIGNATURES: [u16; 11] = [
        0x0804, 0x0805, 0x0806, 0x0401, 0x0501, 0x0601, 0x0403, 0x0503, 0x0603, 0x0201, 0x0203,
    ];
    let list = |items: &[u16]| -> Vec<u8> {
        let bytes: Vec<u8> = items.iter().flat_map(|item| item.to_be_bytes()).collect();
        sized(&bytes)
    };
    let extension = |kind: u16, body: &[u8]| [&kind.to_be_bytes()[..], &sized(body)].concat();
    let extensions = [
        extension(0x000a, &list(&GROUPS)),
        extension(0x000b, &[1, 0]),
        extension(0x000d, &list(&SIGNATURES)),
        extension(0x0017, &[]),
    ]
    .concat();
    let body = [
        &[3, 3][..],
        &[0x4b; 32],
        // 没有会话编号
        &[0],
        &list(&SUITES),
        // 不压缩
        &[1, 0],
        &sized(&extensions),
    ]
    .concat();
    let message = [&[1, 0][..], &(body.len() as u16).to_be_bytes(), &body].concat();
    [&[0x16, 3, 1][..], &sized(&message)].concat()
}

/// 前面加上两个字节的长度。
fn sized(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u16).to_be_bytes()[..], bytes].concat()
}

/// 从服务器的握手里读出它自己的那张证书。
fn read_certificate(from: &mut impl Read) -> Result<Vec<u8>> {
    /// 证书连同整条链最多这么多字节
    const MOST: usize = 256 * 1024;
    let mut said: Vec<u8> = Vec::new();
    loop {
        // 一条握手消息可以拆在几段里，一段里也可以有几条
        while let Some((kind, body, rest)) = message(&said) {
            if kind == 11 {
                let chain = body.get(3..).unwrap_or_default();
                let first = counted(chain).map(|(first, _)| first.to_vec());
                return first.context("the server sent no certificate");
            }
            said = rest.to_vec();
        }
        let mut head = [0; 5];
        from.read_exact(&mut head)?;
        let length = usize::from(u16::from_be_bytes([head[3], head[4]]));
        if head[0] != 0x16 || said.len() + length > MOST {
            bail!("the TLS handshake failed");
        }
        let start = said.len();
        said.resize(start + length, 0);
        from.read_exact(&mut said[start..])?;
    }
}

/// 头一条完整的握手消息：种类、内容、后面剩下的。
fn message(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (kind, rest) = bytes.split_first()?;
    let (body, rest) = counted(rest)?;
    Some((*kind, body, rest))
}

/// 前面三个字节是长度的一段，和后面剩下的。
fn counted(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (head, rest) = bytes.split_at_checked(3)?;
    let length = head
        .iter()
        .fold(0, |sum, byte| sum << 8 | usize::from(*byte));
    rest.split_at_checked(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn counted_bytes(bytes: &[u8]) -> Vec<u8> {
        [&(bytes.len() as u32).to_be_bytes()[1..], bytes].concat()
    }

    /// 服务器的回答：ServerHello、两张证书，切成 `cut` 个字节一段。
    fn flight(cut: usize) -> Vec<u8> {
        let chain = [counted_bytes(b"first"), counted_bytes(b"second")].concat();
        let said = [
            [&[2][..], &counted_bytes(&[3; 40])].concat(),
            [&[11][..], &counted_bytes(&counted_bytes(&chain))].concat(),
        ]
        .concat();
        let record = |part: &[u8]| [&[0x16, 3, 3][..], &sized(part)].concat();
        said.chunks(cut).flat_map(record).collect()
    }

    #[test]
    fn 取头一张证书_消息拆在几段里也行() {
        for cut in [1, 7, 44, 4096] {
            let bytes = flight(cut);
            let certificate = read_certificate(&mut bytes.as_slice()).unwrap();
            assert_eq!(certificate, b"first", "{cut}");
        }
    }

    #[test]
    fn 不是握手的报错() {
        let alert = [0x15, 3, 3, 0, 2, 2, 40];
        assert!(read_certificate(&mut alert.as_slice()).is_err());
        assert!(read_certificate(&mut [].as_slice()).is_err());
    }

    #[test]
    fn 只认答应了加密的() {
        let agreed = [
            3, 0, 0, 19, 14, 0xd0, 0, 0, 0x12, 0x34, 0, 2, 0, 8, 0, 2, 0, 0, 0,
        ];
        assert!(negotiated(&mut agreed.as_slice()).is_ok());
        let mut refused = agreed;
        refused[11] = 3;
        assert!(negotiated(&mut refused.as_slice()).is_err());
        // 老的服务器：没有这一段
        let plain = [3, 0, 0, 11, 6, 0xd0, 0, 0, 0x12, 0x34, 0];
        assert!(negotiated(&mut plain.as_slice()).is_err());
        assert!(negotiated(&mut b"SSH-2.0-OpenSSH_9.9\r\n".as_slice()).is_err());
    }

    #[test]
    fn 从头到尾走一遍() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let answering = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut asked = [0; 19];
            stream.read_exact(&mut asked).unwrap();
            assert_eq!(asked, REQUEST);
            let agreed = [3, 0, 0, 19, 14, 0xd0, 0, 0, 0, 0, 0, 2, 0, 8, 0, 2, 0, 0, 0];
            stream.write_all(&agreed).unwrap();
            let mut head = [0; 5];
            stream.read_exact(&mut head).unwrap();
            let mut said = vec![0; usize::from(u16::from_be_bytes([head[3], head[4]]))];
            stream.read_exact(&mut said).unwrap();
            // ClientHello，长度对得上
            let (kind, body, rest) = message(&said).unwrap();
            assert_eq!((kind, &body[..2], rest.len()), (1, &[3, 3][..], 0));
            stream.write_all(&flight(100)).unwrap();
        });
        let certificate = certificate(&at, Duration::from_secs(5)).unwrap();
        answering.join().unwrap();
        assert_eq!(fingerprint(&certificate), fingerprint(b"first"));
        assert_eq!(fingerprint(b"").len(), 64);
    }

    /// 真的远程桌面：KUAI_RDP=地址:端口。
    #[test]
    #[ignore = "要一台开着远程桌面的 Windows"]
    fn 读真的证书() {
        let at = std::env::var("KUAI_RDP").unwrap().parse().unwrap();
        let certificate = certificate(&at, Duration::from_secs(5)).unwrap();
        println!("{} {}", certificate.len(), fingerprint(&certificate));
        assert_eq!(certificate[0], 0x30);
    }
}
