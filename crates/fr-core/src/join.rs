//! 加入码：新机器凭它加入一台已有的主机，之后名单、登录都通（见 [`crate::pass`]）。
//!
//! 已有的那台 G 生成一个 12 位的短码（[`TTL`] 秒内有效，用一次作废），连同自己的地址、主机公钥拼成一串（[`Invite`]），复制过去；
//! 手抄的只抄短码，另填地址和账户。新机器 N 用短码算出一把临时密钥登录 G，在上面只能运行 `kuai --pair <编号>`：
//!
//! 1. N 交上自己的 [`Hello`]；G 核对了，放行 N，回自己的 [`Welcome`]；
//! 2. N 核对了，放行 G，照 G 的地址把它加进名单，用自己的钥匙连过去交换一次。
//!
//! 密钥由 `Argon2id(短码, 盐 = G 的 SSH 主机公钥)` 算出两段：一段是临时密钥的种子，一段拿来证明自己知道短码
//! （[`Hello::proof`]、[`Welcome::proof`]）。手填地址时 N 不知道连到的是不是 G，靠它认：冒充的不知道短码，答不对，N 什么都不
//! 交换。加入码里没有私钥，短码以外的都不用保密。

use serde::{Deserialize, Serialize};

use crate::replica::Member;

/// 多久有效（秒）
pub const TTL: u64 = 600;
/// 短码几位
pub const CODE_LEN: usize = 12;
/// 短码用的字：不含易混的 0、O、1、I、L
pub const LETTERS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
/// 整串的开头
pub const PREFIX: &str = "kuai-join:";
const VERSION: u32 = 1;

/// 整串里的。字段名短：好复制。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub v: u32,
    /// 短码
    pub c: String,
    /// 登录的账户
    pub u: String,
    /// 地址（`主机:端口`），好的在前
    pub a: Vec<String>,
    /// SSH 主机公钥（类型和内容）
    pub p: Vec<String>,
}

impl Invite {
    pub fn encode(&self) -> String {
        let invite = Invite {
            v: VERSION,
            ..self.clone()
        };
        let text = serde_json::to_string(&invite).unwrap_or_default();
        let text = crate::b64::encode(text.as_bytes());
        // 只用复制、粘贴不会断开的字
        let text = text
            .trim_end_matches('=')
            .replace('+', "-")
            .replace('/', "_");
        format!("{PREFIX}{text}")
    }

    /// 读一整串；中间断了行、带空格的也认。不是加入码、不是这一版是 None。
    pub fn decode(text: &str) -> Option<Invite> {
        let text: String = text.split_whitespace().collect();
        let mut text = text
            .strip_prefix(PREFIX)?
            .replace('-', "+")
            .replace('_', "/");
        while !text.len().is_multiple_of(4) {
            text.push('=');
        }
        let invite: Invite = serde_json::from_slice(&crate::b64::decode(&text)?).ok()?;
        let sound = invite.v == VERSION && clean(&invite.c).is_some() && !invite.a.is_empty();
        sound.then_some(invite)
    }
}

/// 短码收拾成 [`CODE_LEN`] 个字：大小写、横线、空格不论；位数不对、有别的字是 None。
pub fn clean(text: &str) -> Option<String> {
    let code: String = (text.chars())
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let sound = code.len() == CODE_LEN && code.bytes().all(|c| LETTERS.contains(&c));
    sound.then_some(code)
}

/// 短码给人看的写法：四个一组。
pub fn shown(code: &str) -> String {
    let groups: Vec<&str> = (0..code.len())
        .step_by(4)
        .map(|at| &code[at..code.len().min(at + 4)])
        .collect();
    groups.join("-")
}

/// 新机器交上来的（一行 JSON）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub machine: String,
    /// 它自己报的：名称、公钥、地址
    pub member: Member,
    pub proof: String,
}

/// 回给新机器的（一行 JSON）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub machine: String,
    pub member: Member,
    pub proof: String,
    /// 没成的原因；别的都是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// 没成是因为新机器和这台的标识一样：它是克隆出来的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub twin: bool,
}

/// `proof` 证明的那段：两台各自的标识和公钥，连的是哪个 SSH 服务。`welcome` 里带上对方的 [`Hello`]。
pub fn claim(host_key: &str, hello: (&str, &Member), welcome: Option<(&str, &Member)>) -> String {
    let own = |(machine, member): (&str, &Member)| member.text(machine);
    let role = if welcome.is_some() {
        "welcome"
    } else {
        "hello"
    };
    let theirs = welcome.map(own).unwrap_or_default();
    format!("kuai-join\n{role}\n{host_key}\n{}\n{theirs}", own(hello))
}

/// `host.join.start` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartAsk {
    /// 另外填的地址（公网的、做了端口映射的），排在最前
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

/// `host.join.start` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub id: String,
    /// 短码（[`shown`]）
    pub code: String,
    /// 整串（[`Invite::encode`]）
    pub text: String,
    /// 手填时要的账户、地址
    pub user: String,
    pub addresses: Vec<String>,
    /// 什么时候过期（1970 年以来的秒数）
    pub expires: u64,
    /// Windows 上要以管理员身份写公钥：客户端照着运行（弹 UAC），再用 `pair.wait` 等它办完
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevate: Option<crate::protocol::Elevate>,
}

/// `host.join.state` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// 还在等
    pub waiting: bool,
    /// 加入了的那台叫什么；过期、作废了是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
}

/// `host.join` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinAsk {
    /// 整串，或者短码
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// 只有短码时填的地址（ssh 的目标，`用户名@地址:端口`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub destination: String,
    /// 没有加入码，用密码登录的：名单里的编号，已经添加、连上了
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

/// `host.join` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Joined {
    /// 加入的是哪台（名单里的编号）
    pub server: String,
    pub name: String,
    /// 现在名单里另外有几台
    pub hosts: usize,
    /// 那台自己不能连接其他主机，引荐不了：已经替这台请求，等别处允许
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
    /// 各台要登录这台，得以管理员身份写公钥：客户端照着运行（弹 UAC），再用 `pair.wait` 等它办完
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevate: Option<crate::protocol::Elevate>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 整串_拼了读得回来_断了行的也认() {
        let invite = Invite {
            v: 0,
            c: "K7QM4XPD9R2T".into(),
            u: "开发".into(),
            a: vec!["10.0.0.5:22".into(), "example.com:2222".into()],
            p: vec!["ssh-ed25519 AAAA+/x".into()],
        };
        let text = invite.encode();
        assert!(text.starts_with(PREFIX) && !text.contains(['+', '/', '=', ' ']));
        let (head, tail) = text.split_at(40);
        let back = Invite::decode(&format!("  {head}\r\n {tail}\n")).unwrap();
        assert_eq!(Invite { v: 0, ..back }, invite);
        for bad in [
            "",
            "kuai-join:",
            "kuai-join:AAAA",
            &text[1..],
            "K7QM-4XPD-9R2T",
        ] {
            assert_eq!(Invite::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn 短码_大小写横线不论_别的字不认() {
        assert_eq!(clean(" k7qm-4xpd 9r2t ").as_deref(), Some("K7QM4XPD9R2T"));
        assert_eq!(shown("K7QM4XPD9R2T"), "K7QM-4XPD-9R2T");
        for bad in ["", "K7QM-4XPD", "K7QM-4XPD-9R2O", "K7QM-4XPD-9R2T-2"] {
            assert_eq!(clean(bad), None, "{bad}");
        }
        assert_eq!(LETTERS.len(), 31);
    }

    #[test]
    fn 证明的那段_换了谁的公钥_换了服务都不一样() {
        let member = |key: &str| Member {
            key: key.into(),
            ..Member::default()
        };
        let (a, b) = (member("a"), member("b"));
        let all = [
            claim("host", ("m1", &a), None),
            claim("host", ("m1", &b), None),
            claim("other", ("m1", &a), None),
            claim("host", ("m1", &a), Some(("m2", &b))),
            claim("host", ("m1", &a), Some(("m2", &a))),
        ];
        let kinds: std::collections::BTreeSet<&String> = all.iter().collect();
        assert_eq!(kinds.len(), all.len());
    }
}
