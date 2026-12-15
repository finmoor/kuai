//! WebSocket（RFC 6455）服务端的这一头：握手的应答值、读写帧。
//!
//! 只做网关要的：二进制消息的内容接成字节流。浏览器发来的每条消息装一段协议的字节（不要求和协议的
//! 消息对齐），这边发出去的一次写就是一条二进制消息。没有扩展（压缩）、没有子协议。

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use crate::sync::LockExt as _;

/// 握手时拼在对方的 `Sec-WebSocket-Key` 后面的固定字符串。
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const OP_CONTINUE: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

/// `Sec-WebSocket-Accept` 的值。
pub fn accept_key(key: &str) -> String {
    let mut text = key.trim().as_bytes().to_vec();
    text.extend_from_slice(GUID.as_bytes());
    fr_core::b64::encode(&sha1(&text))
}

/// SHA-1。只有握手用它（协议规定的，不当安全用），为它加一个依赖不值得。
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A827999),
                20..40 => (b ^ c ^ d, 0x6ED9EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (sum, add) in h.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(add);
        }
    }
    let mut out = [0u8; 20];
    for (bytes, word) in out.chunks_exact_mut(4).zip(h) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// 写的那一头，读的一头回 pong、close 时也经它写，所以带锁。
pub struct Sender<W: Write>(Arc<Mutex<W>>);

impl<W: Write> Clone for Sender<W> {
    fn clone(&self) -> Self {
        Sender(self.0.clone())
    }
}

impl<W: Write> Sender<W> {
    pub fn new(writer: W) -> Sender<W> {
        Sender(Arc::new(Mutex::new(writer)))
    }

    /// 写一帧（不分片、不带掩码：服务端发的都这样）。
    fn frame(&self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut head = [0u8; 10];
        head[0] = 0x80 | opcode;
        let head = match payload.len() {
            len @ 0..126 => {
                head[1] = len as u8;
                &head[..2]
            }
            len @ 126..=0xFFFF => {
                head[1] = 126;
                head[2..4].copy_from_slice(&(len as u16).to_be_bytes());
                &head[..4]
            }
            len => {
                head[1] = 127;
                head[2..10].copy_from_slice(&(len as u64).to_be_bytes());
                &head[..10]
            }
        };
        let mut writer = self.0.locked();
        writer.write_all(head)?;
        writer.write_all(payload)?;
        writer.flush()
    }

    /// 关闭帧（状态码 1000 正常、1008 不合规矩、1011 这边出错）。
    pub fn close(&self, code: u16) {
        let _ = self.frame(OP_CLOSE, &code.to_be_bytes());
    }
}

/// 一次 `write` 发一条二进制消息。
impl<W: Write> Write for Sender<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.frame(OP_BINARY, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.locked().flush()
    }
}

/// 读的那一头：对方发来的消息的内容接成字节流；读到关闭帧、连接断开是结尾。
pub struct Reader<R: Read, W: Write> {
    inner: R,
    sender: Sender<W>,
    /// 正在读的这一帧还剩多少内容没给出去
    left: u64,
    mask: [u8; 4],
    /// 这一帧已经给出去多少（掩码按它对齐）
    at: usize,
    done: bool,
}

impl<R: Read, W: Write> Reader<R, W> {
    pub fn new(inner: R, sender: Sender<W>) -> Reader<R, W> {
        Reader {
            inner,
            sender,
            left: 0,
            mask: [0; 4],
            at: 0,
            done: false,
        }
    }

    /// 读下一帧的头。数据帧记下长度和掩码；控制帧当场处理。返回 false：对方关了。
    fn next_frame(&mut self) -> io::Result<bool> {
        let mut head = [0u8; 2];
        if let Err(err) = self.inner.read_exact(&mut head) {
            return match err.kind() {
                io::ErrorKind::UnexpectedEof => Ok(false),
                _ => Err(err),
            };
        }
        let opcode = head[0] & 0x0F;
        // 没协商扩展，保留位必须是 0；客户端发的必须带掩码
        if head[0] & 0x70 != 0 || head[1] & 0x80 == 0 {
            self.sender.close(1002);
            return Err(io::ErrorKind::InvalidData.into());
        }
        let len = match head[1] & 0x7F {
            126 => {
                let mut ext = [0u8; 2];
                self.inner.read_exact(&mut ext)?;
                u64::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0u8; 8];
                self.inner.read_exact(&mut ext)?;
                u64::from_be_bytes(ext)
            }
            len => u64::from(len),
        };
        self.inner.read_exact(&mut self.mask)?;
        match opcode {
            OP_CONTINUE | OP_TEXT | OP_BINARY => {
                self.left = len;
                self.at = 0;
                Ok(true)
            }
            OP_CLOSE | OP_PING | OP_PONG => {
                // 控制帧的内容最多 125 字节
                if len > 125 {
                    self.sender.close(1002);
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut payload = vec![0u8; len as usize];
                self.inner.read_exact(&mut payload)?;
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= self.mask[i % 4];
                }
                match opcode {
                    OP_CLOSE => {
                        self.sender.close(1000);
                        Ok(false)
                    }
                    OP_PING => {
                        self.sender.frame(OP_PONG, &payload)?;
                        Ok(true)
                    }
                    _ => Ok(true),
                }
            }
            _ => {
                self.sender.close(1002);
                Err(io::ErrorKind::InvalidData.into())
            }
        }
    }
}

impl<R: Read, W: Write> Read for Reader<R, W> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        while self.left == 0 {
            if !self.next_frame()? {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let got = self.inner.read(&mut buf[..want])?;
        if got == 0 {
            self.done = true;
            return Ok(0);
        }
        for byte in &mut buf[..got] {
            *byte ^= self.mask[self.at % 4];
            self.at += 1;
        }
        self.left -= got as u64;
        Ok(got)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6455 第 1.3 节的例子。
    #[test]
    fn 握手的应答值() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn sha1_的标准样例() {
        let hex = |bytes: [u8; 20]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        // 跨两个分组
        assert_eq!(
            hex(sha1(&[b'a'; 100])),
            "7f9000257a4918d7072655ea468540cdcbd42e0c"
        );
    }

    /// 客户端发的一帧（带掩码）。
    fn masked(opcode: u8, fin: bool, payload: &[u8]) -> Vec<u8> {
        let mask = [0x11, 0x22, 0x33, 0x44];
        let mut out = vec![if fin { 0x80 } else { 0 } | opcode];
        match payload.len() {
            len @ 0..126 => out.push(0x80 | len as u8),
            len @ 126..=0xFFFF => {
                out.push(0x80 | 126);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            }
            len => {
                out.push(0x80 | 127);
                out.extend_from_slice(&(len as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    /// 写出去的内容留在这里看。
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.locked().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn 几条消息接成一串字节() {
        let mut wire = masked(OP_BINARY, true, b"{\"id\":1}\n");
        // 分片的一条、中间夹着 ping
        wire.extend(masked(OP_BINARY, false, b"abc"));
        wire.extend(masked(OP_PING, true, b"hi"));
        wire.extend(masked(OP_CONTINUE, true, b"def"));
        let long = vec![7u8; 70_000];
        wire.extend(masked(OP_BINARY, true, &long));
        wire.extend(masked(OP_CLOSE, true, &1000u16.to_be_bytes()));
        wire.extend(masked(OP_BINARY, true, b"after close"));

        let sink = Sink::default();
        let mut reader = Reader::new(&wire[..], Sender::new(sink.clone()));
        let mut got = Vec::new();
        reader.read_to_end(&mut got).unwrap();
        let mut want = b"{\"id\":1}\nabcdef".to_vec();
        want.extend(&long);
        assert_eq!(got, want);
        // 回了 pong（原样带回内容）和关闭帧
        assert_eq!(
            *sink.0.locked(),
            [
                &[0x80 | OP_PONG, 2, b'h', b'i'][..],
                &[0x80 | OP_CLOSE, 2, 0x03, 0xE8]
            ]
            .concat()
        );
    }

    #[test]
    fn 不带掩码的帧不收() {
        let sink = Sink::default();
        let mut reader = Reader::new(&[0x82u8, 1, b'x'][..], Sender::new(sink));
        assert!(reader.read(&mut [0u8; 8]).is_err());
    }

    #[test]
    fn 一次写就是一条二进制消息() {
        let sink = Sink::default();
        let mut sender = Sender::new(sink.clone());
        sender.write_all(b"hello").unwrap();
        sender.write_all(&vec![1u8; 300]).unwrap();
        sender.write_all(&vec![2u8; 70_000]).unwrap();
        let out = sink.0.locked().clone();
        assert_eq!(&out[..7], &[0x82, 5, b'h', b'e', b'l', b'l', b'o']);
        assert_eq!(&out[7..11], &[0x82, 126, 0x01, 0x2C]);
        let at = 11 + 300;
        assert_eq!(&out[at..at + 2], &[0x82, 127]);
        assert_eq!(
            u64::from_be_bytes(out[at + 2..at + 10].try_into().unwrap()),
            70_000
        );
        assert_eq!(out.len(), at + 10 + 70_000);
    }
}
