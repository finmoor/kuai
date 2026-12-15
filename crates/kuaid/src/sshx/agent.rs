//! 直传（[`super::direct`]）时 kuaid 自己当的 ssh-agent：只有一把私钥，只给登录那一台用、只签一次。
//!
//! 来源主机上的 ssh 经转发的代理登录目标。OpenSSH 8.9 起，ssh 用代理前先报这条连接连的是哪台
//! （`session-bind@openssh.com`：对方的主机密钥、会话标识和对方对会话标识的签名）。这里核对签名、
//! 认主机密钥：最后报的是目标（不是再往下转发）才列出这把钥匙、才肯签；签的内容得是这条会话里登录
//! 目标那个用户的请求。签过一次，之后谁来都不签。
//!
//! 协议见 draft-miller-ssh-agent；会话绑定见 OpenSSH 的 PROTOCOL.agent。

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use signature::{Signer as _, Verifier};
use ssh_key::{PrivateKey, PublicKey, Signature};

const FAILURE: u8 = 5;
const SUCCESS: u8 = 6;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const EXTENSION: u8 = 27;
/// 登录请求（RFC 4252）
const USERAUTH_REQUEST: u8 = 50;
const SESSION_BIND: &str = "session-bind@openssh.com";
/// 一条消息最大这么长（防着坏数据要一大块内存）
const MESSAGE_MAX: usize = 256 * 1024;

/// 能用这把钥匙的条件。
pub struct Gate {
    key: PrivateKey,
    /// 公钥（线上的写法）
    blob: Vec<u8>,
    /// 目标的主机密钥（`known_hosts` 里记着的那几把）
    hosts: Vec<PublicKey>,
    /// 登录目标的用户名
    user: String,
    used: AtomicBool,
}

impl Gate {
    /// `key` 已解开（没设口令或用口令解过）。
    pub fn new(key: PrivateKey, hosts: Vec<PublicKey>, user: &str) -> anyhow::Result<Gate> {
        let blob = key.public_key().to_bytes()?;
        Ok(Gate {
            key,
            blob,
            hosts,
            user: user.to_string(),
            used: AtomicBool::new(false),
        })
    }

    /// 签过了。
    pub fn used(&self) -> bool {
        self.used.load(Ordering::SeqCst)
    }
}

/// 一条连接上最后报的绑定：会话标识、是不是还要往下转发、是不是目标。
#[derive(Default)]
struct Bound {
    session: Vec<u8>,
    forwarding: bool,
    target: bool,
}

/// 照协议回答一条连接，直到对方断开。
pub fn serve(stream: &mut (impl Read + Write), gate: &Gate) {
    let mut bound: Option<Bound> = None;
    while let Some(message) = read_message(stream) {
        let reply = answer(&message, gate, &mut bound);
        let mut out = (reply.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&reply);
        if stream
            .write_all(&out)
            .and_then(|()| stream.flush())
            .is_err()
        {
            return;
        }
    }
}

fn read_message(stream: &mut impl Read) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len).ok()?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MESSAGE_MAX {
        return None;
    }
    let mut message = vec![0u8; len];
    stream.read_exact(&mut message).ok()?;
    Some(message)
}

/// 一条请求的回答（不带长度）。
fn answer(message: &[u8], gate: &Gate, bound: &mut Option<Bound>) -> Vec<u8> {
    let mut reader = Reader(&message[1..]);
    let ok = |bound: &Option<Bound>| bound.as_ref().is_some_and(|b| b.target && !b.forwarding);
    match message[0] {
        // 绑定到目标以前一把也不列：经过的那几台的 ssh 不会拿它去登录别处
        REQUEST_IDENTITIES => {
            let mut out = vec![IDENTITIES_ANSWER];
            match ok(bound) && !gate.used() {
                true => {
                    put_u32(&mut out, 1);
                    put_string(&mut out, &gate.blob);
                    put_string(&mut out, b"kuai");
                }
                false => put_u32(&mut out, 0),
            }
            out
        }
        SIGN_REQUEST => match sign(&mut reader, gate, bound) {
            Some(signature) => {
                let mut out = vec![SIGN_RESPONSE];
                put_string(&mut out, &signature);
                out
            }
            None => vec![FAILURE],
        },
        EXTENSION => match bind(&mut reader, gate) {
            Some(new) => {
                *bound = Some(new);
                vec![SUCCESS]
            }
            None => vec![FAILURE],
        },
        _ => vec![FAILURE],
    }
}

/// `session-bind@openssh.com`：核对对方对会话标识的签名，记下连的是不是目标。
fn bind(reader: &mut Reader, gate: &Gate) -> Option<Bound> {
    if reader.string()? != SESSION_BIND.as_bytes() {
        return None;
    }
    let host = PublicKey::from_bytes(reader.string()?).ok()?;
    let session = reader.string()?.to_vec();
    let signature = Signature::try_from(reader.string()?).ok()?;
    let forwarding = reader.byte()? != 0;
    Verifier::verify(host.key_data(), &session, &signature).ok()?;
    let target = (gate.hosts.iter()).any(|known| known.key_data() == host.key_data());
    Some(Bound {
        session,
        forwarding,
        target,
    })
}

/// 签名请求：钥匙是这把、绑定的是目标、签的是这条会话里登录目标那个用户的请求、还没签过。
fn sign(reader: &mut Reader, gate: &Gate, bound: &Option<Bound>) -> Option<Vec<u8>> {
    let bound = bound.as_ref().filter(|b| b.target && !b.forwarding)?;
    if reader.string()? != gate.blob.as_slice() {
        return None;
    }
    let data = reader.string()?;
    if !userauth_for(data, &bound.session, gate) {
        return None;
    }
    // 先占上：同时来的两个请求只签一个
    if gate.used.swap(true, Ordering::SeqCst) {
        return None;
    }
    let signature: Signature = gate.key.try_sign(data).ok()?;
    Vec::<u8>::try_from(signature).ok()
}

/// 要签的是登录请求：会话标识对得上、用户是目标的那个、用的是这把钥匙。带主机密钥的写法
/// （`publickey-hostbound-v00@openssh.com`）里的主机密钥也得是目标的。
fn userauth_for(data: &[u8], session: &[u8], gate: &Gate) -> bool {
    let check = || -> Option<bool> {
        let mut reader = Reader(data);
        let ok = reader.string()? == session
            && reader.byte()? == USERAUTH_REQUEST
            && reader.string()? == gate.user.as_bytes()
            && reader.string()? == b"ssh-connection";
        if !ok {
            return Some(false);
        }
        let method = reader.string()?;
        if reader.byte()? == 0 {
            return Some(false);
        }
        let _algorithm = reader.string()?;
        if reader.string()? != gate.blob.as_slice() {
            return Some(false);
        }
        match method {
            b"publickey" => Some(reader.0.is_empty()),
            b"publickey-hostbound-v00@openssh.com" => {
                let host = PublicKey::from_bytes(reader.string()?).ok()?;
                let known = (gate.hosts.iter()).any(|key| key.key_data() == host.key_data());
                Some(known && reader.0.is_empty())
            }
            _ => Some(false),
        }
    };
    check().unwrap_or(false)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let len = u32::from_be_bytes(self.0.get(..4)?.try_into().ok()?) as usize;
        let body = self.0.get(4..4 + len)?;
        self.0 = &self.0[4 + len..];
        Some(body)
    }
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_key::Algorithm;
    use ssh_key::private::{Ed25519Keypair, KeypairData};

    fn keypair(seed: u8) -> PrivateKey {
        let pair = Ed25519Keypair::from_seed(&[seed; 32]);
        PrivateKey::new(KeypairData::Ed25519(pair), "").unwrap()
    }

    /// 主机对会话标识签名后的绑定请求。
    fn bind_request(host: &PrivateKey, session: &[u8], forwarding: bool) -> Vec<u8> {
        let signature: Signature = host.try_sign(session).unwrap();
        let mut out = vec![EXTENSION];
        put_string(&mut out, SESSION_BIND.as_bytes());
        put_string(&mut out, &host.public_key().to_bytes().unwrap());
        put_string(&mut out, session);
        put_string(&mut out, &Vec::<u8>::try_from(signature).unwrap());
        out.push(forwarding as u8);
        out
    }

    fn userauth(session: &[u8], user: &str, key: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        put_string(&mut data, session);
        data.push(USERAUTH_REQUEST);
        put_string(&mut data, user.as_bytes());
        put_string(&mut data, b"ssh-connection");
        put_string(&mut data, b"publickey");
        data.push(1);
        put_string(&mut data, Algorithm::Ed25519.as_str().as_bytes());
        put_string(&mut data, key);
        data
    }

    fn sign_request(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = vec![SIGN_REQUEST];
        put_string(&mut out, key);
        put_string(&mut out, data);
        put_u32(&mut out, 0);
        out
    }

    fn identities(reply: &[u8]) -> u32 {
        assert_eq!(reply[0], IDENTITIES_ANSWER);
        u32::from_be_bytes(reply[1..5].try_into().unwrap())
    }

    #[test]
    fn 只给目标用_只签一次() {
        let (login, target, middle) = (keypair(1), keypair(2), keypair(3));
        let gate = Gate::new(login.clone(), vec![target.public_key().clone()], "ops").unwrap();
        let blob = login.public_key().to_bytes().unwrap();
        let list = [REQUEST_IDENTITIES];
        // 没绑定、绑的是经过的那台、或者要往下转发：一把也不列，也不签
        let mut bound = None;
        assert_eq!(identities(&answer(&list, &gate, &mut bound)), 0);
        let request = bind_request(&middle, b"s-mid", false);
        assert_eq!(answer(&request, &gate, &mut bound), [SUCCESS]);
        assert_eq!(identities(&answer(&list, &gate, &mut bound)), 0);
        let data = userauth(b"s-mid", "ops", &blob);
        assert_eq!(
            answer(&sign_request(&blob, &data), &gate, &mut bound),
            [FAILURE]
        );
        let request = bind_request(&target, b"s1", true);
        assert_eq!(answer(&request, &gate, &mut bound), [SUCCESS]);
        assert_eq!(identities(&answer(&list, &gate, &mut bound)), 0);
        // 签名不对的绑定不认
        let mut forged = bind_request(&target, b"s1", false);
        let at = forged.len() - 2;
        forged[at] ^= 1;
        assert_eq!(answer(&forged, &gate, &mut bound), [FAILURE]);
        // 绑定到目标：列出来；签别的会话、别的用户的不签
        let request = bind_request(&target, b"s1", false);
        assert_eq!(answer(&request, &gate, &mut bound), [SUCCESS]);
        assert_eq!(identities(&answer(&list, &gate, &mut bound)), 1);
        for data in [
            userauth(b"s2", "ops", &blob),
            userauth(b"s1", "root", &blob),
        ] {
            assert_eq!(
                answer(&sign_request(&blob, &data), &gate, &mut bound),
                [FAILURE]
            );
        }
        // 签一次，签出来的对得上公钥
        let data = userauth(b"s1", "ops", &blob);
        let reply = answer(&sign_request(&blob, &data), &gate, &mut bound);
        assert_eq!(reply[0], SIGN_RESPONSE);
        let signature = Signature::try_from(Reader(&reply[1..]).string().unwrap()).unwrap();
        assert!(Verifier::verify(login.public_key().key_data(), &data, &signature).is_ok());
        // 第二次不签，也不再列
        assert_eq!(
            answer(&sign_request(&blob, &data), &gate, &mut bound),
            [FAILURE]
        );
        assert_eq!(identities(&answer(&list, &gate, &mut bound)), 0);
    }

    #[test]
    fn 经连接一问一答() {
        let (login, target) = (keypair(4), keypair(5));
        let gate = Gate::new(login, vec![target.public_key().clone()], "ops").unwrap();
        let mut input = Vec::new();
        for message in [vec![REQUEST_IDENTITIES], vec![99]] {
            put_u32(&mut input, message.len() as u32);
            input.extend_from_slice(&message);
        }
        struct Duplex(std::io::Cursor<Vec<u8>>, Vec<u8>);
        impl Read for Duplex {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Write for Duplex {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.1.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut stream = Duplex(std::io::Cursor::new(input), Vec::new());
        serve(&mut stream, &gate);
        assert_eq!(
            stream.1,
            [
                0,
                0,
                0,
                5,
                IDENTITIES_ANSWER,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                1,
                FAILURE
            ]
        );
    }
}
