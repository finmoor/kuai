//! 添加手机（配对）：电脑「设置 → 手机」出二维码，手机扫码后经 SSH 登录这台电脑（见 docs 的
//! `Android客户端/计划.md`「配对」）。手机只登录这一台；名单里的其他主机经它的常驻进程连接（`hello`
//! 带主机的 id），不在它们上面登记手机。
//!
//! 1. 电脑用本机的 `ssh-keygen` 生成一把一次性的临时密钥，请本机的 kuaid 登记它（`pair.start`）：
//!    `authorized_keys` 里一行，只能运行 `kuai --pair <编号>`；跳板机上的只能转发到这台电脑。[`TTL`]
//!    内有效，用一次就删。
//! 2. 二维码（[`Qr`]）带临时私钥、这台电脑的地址、账户、主机公钥和编号，以及经它连接的主机的名字。
//! 3. 手机按二维码核对主机公钥（登录前），用临时密钥登录，把自己的公钥交给 `kuai --pair`
//!    （[`Hello`]）；两边各自算出同一个确认码（[`confirm_code`]），电脑上点「允许」（`pair.answer`）。
//! 4. `kuai --pair` 把手机的公钥写进 `authorized_keys`（跳板机上只许转发），回答手机（[`Reply`]）；
//!    手机再用自己的密钥试连这台电脑。
//!
//! 手机的公钥那一行带注释 [`PHONE_MARK`]，电脑列出、移除手机（`phone.list`、`phone.remove`）认它。

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// 临时密钥多久有效（秒）
pub const TTL: u64 = 600;
/// 手机交上公钥以后等电脑上点「允许」多久（秒）
pub const ANSWER: u64 = 120;
/// 手机公钥那一行的注释开头：`kuai-phone:<名字>`
pub const PHONE_MARK: &str = "kuai-phone:";
/// 临时密钥那一行的注释开头：`kuai-pair:<编号>`
pub const PAIR_MARK: &str = "kuai-pair:";
/// 二维码的格式版本。2：跳板机可以是 SSH 主机（不装常驻进程，[`QrHost::t`] 是空的），手机只经它转发、
/// 不在它上面交公钥。3：手机只登录这台电脑（[`Qr::h`] 只有它），其他主机经它连接（[`Qr::s`]）；
/// 1、2 两版是手机逐台登录，不再读
pub const QR_VERSION: u32 = 3;

/// `pair.start` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    /// 这一次添加（一个二维码）的编号：确认码用它算
    pub batch: String,
    /// 临时公钥（OpenSSH 格式的一行）
    pub key: String,
    /// 跳板机：手机只许转发到这些地址（`主机:端口`）；空的是普通主机
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<String>,
    /// 手机的公钥在这台上也只许转发（只当跳板机、不是同时选中的主机）
    #[serde(default)]
    pub jump_only: bool,
}

/// `pair.start` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    /// 登录用的账户
    pub user: String,
    /// 主机公钥（OpenSSH 格式的一行，按手机优先用的排：ed25519、ECDSA）
    pub host_keys: Vec<String>,
    /// Windows 主机上要以管理员身份写公钥（本机的常驻进程没提权）：客户端照着运行（弹 UAC），再用
    /// `pair.wait` 等它办完
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevate: Option<crate::protocol::Elevate>,
}

/// 一次配对现在到哪一步了。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    /// 等手机扫码
    Waiting,
    /// 手机交了公钥，等电脑上允许
    Asked {
        /// 手机的名字
        name: String,
        /// 手机的公钥
        key: String,
        code: String,
    },
    /// 电脑上允许了，等主机登记
    Allowed,
    /// 登记好了
    Done,
    /// 电脑上拒绝了
    Denied,
    /// 过期了、电脑上作废了
    Expired,
    Failed {
        reason: String,
    },
}

/// `pair.list` 的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub id: String,
    pub batch: String,
    #[serde(flatten)]
    pub phase: Phase,
    /// 什么时候过期（1970 年以来的秒数）
    pub expires: u64,
}

/// `pair.answer` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub allow: bool,
}

/// 手机交给 `kuai --pair` 的（一行 JSON）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// 手机的公钥（OpenSSH 格式的一行）
    pub key: String,
    /// 手机的名字（电脑上列出、确认时看）
    pub name: String,
}

/// `kuai --pair` 回答手机的（一行一个 JSON）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// 收到公钥：两边显示这个确认码，等电脑上允许
    Code {
        code: String,
    },
    /// 登记好了
    Done,
    Error {
        reason: String,
    },
}

/// 二维码里的。字段名短：二维码越小越好扫。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Qr {
    /// 格式版本（写的时候按 [`Qr::needs`]，最高 [`QR_VERSION`]）
    pub v: u32,
    /// 这一次添加的编号
    pub b: String,
    /// 临时私钥：OpenSSH 格式去掉首尾两行和换行
    pub k: String,
    /// 跳板机；没设是 None。SSH 主机的 [`QrHost::t`] 是空的：手机只用临时密钥登录、经它转发，手机的
    /// 公钥由电脑写进去
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub j: Option<QrHost>,
    /// 手机登录的那台电脑（第 3 版起只有一台）
    pub h: Vec<QrHost>,
    /// 经这台电脑连接的主机的名字（手机核对时列出）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub s: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrHost {
    /// 名字（电脑上的）
    pub n: String,
    /// 地址
    pub a: String,
    /// 端口
    #[serde(default = "ssh_port", skip_serializing_if = "is_ssh_port")]
    pub p: u16,
    /// 账户
    pub u: String,
    /// 主机公钥（OpenSSH 格式的一行去掉注释）
    pub k: String,
    /// 配对的编号（[`Ticket::id`]）
    pub t: String,
}

fn ssh_port() -> u16 {
    22
}

fn is_ssh_port(port: &u16) -> bool {
    *port == 22
}

/// 二维码里的文字前缀：扫到别的码时认得出来
pub const QR_PREFIX: &str = "kuai-pair:";

impl Qr {
    /// 写进二维码的文字（版本写 [`QR_VERSION`]：旧版手机按逐台登录添加，读到它时提示更新）。
    pub fn encode(&self) -> String {
        let qr = Qr {
            v: QR_VERSION,
            ..self.clone()
        };
        format!(
            "{QR_PREFIX}{}",
            serde_json::to_string(&qr).unwrap_or_default()
        )
    }

    /// 读二维码；不是配对的码、不是这一版是 None。
    pub fn decode(text: &str) -> Option<Qr> {
        let qr: Qr = serde_json::from_str(text.trim().strip_prefix(QR_PREFIX)?).ok()?;
        (qr.v == QR_VERSION).then_some(qr)
    }

    /// 是配对的码，但要更新版的手机才读得懂。
    pub fn too_new(text: &str) -> bool {
        Self::version(text).is_some_and(|v| v > u64::from(QR_VERSION))
    }

    /// 是配对的码，但是旧版电脑生成的（手机逐台登录的那种）。
    pub fn too_old(text: &str) -> bool {
        Self::version(text).is_some_and(|v| v < u64::from(QR_VERSION))
    }

    fn version(text: &str) -> Option<u64> {
        let json = text.trim().strip_prefix(QR_PREFIX)?;
        serde_json::from_str::<serde_json::Value>(json)
            .ok()?
            .get("v")?
            .as_u64()
    }

    /// 临时私钥还原成 OpenSSH 格式。
    pub fn private_key(&self) -> String {
        let mut out = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
        for chunk in self.k.as_bytes().chunks(70) {
            out.push_str(&String::from_utf8_lossy(chunk));
            out.push('\n');
        }
        out.push_str("-----END OPENSSH PRIVATE KEY-----\n");
        out
    }
}

/// OpenSSH 格式的私钥收成二维码里的一段（去掉首尾两行和换行）。
pub fn compact_private_key(pem: &str) -> String {
    pem.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect()
}

/// 确认码：这一次添加的编号和手机公钥算出来的四位数，电脑、手机各算各的。
pub fn confirm_code(batch: &str, key: &str) -> String {
    let key = key.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let digest = Sha256::digest(format!("{batch}\n{key}").as_bytes());
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 10_000;
    format!("{number:04}")
}

/// 手机能用的公钥：手机生成的是 P-256，调试版的是 ed25519。
pub fn phone_key_ok(key: &str) -> bool {
    let mut words = key.split_whitespace();
    matches!(
        (words.next(), words.next()),
        (Some("ecdsa-sha2-nistp256" | "ssh-ed25519"), Some(blob)) if blob.len() > 40
            && blob.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
    )
}

/// 手机的名字写进 `authorized_keys` 的注释前收拾一下：只留一行、去掉引号和控制字符、不超过 40 个字。
pub fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .take(40)
        .collect();
    match name.trim() {
        "" => "phone".to_string(),
        name => name.to_string(),
    }
}

/// 内网地址（家里、公司、Tailscale 这种）：手机在外面不一定连得到，经跳板机连。
pub fn private_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                // 运营商级 NAT、Tailscale：100.64.0.0/10
                || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            ip.is_loopback()
                // fc00::/7（唯一本地地址）、fe80::/10（链路本地）
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

/// 主机名或地址是不是内网的：IP 直接看；`.local`、`.lan`、不带点的名字算内网；别的名字去解析，
/// 解析不了也算（跳板机那边也许解析得了）。会阻塞（解析）。
pub fn private_host(host: &str, port: u16) -> bool {
    use std::net::ToSocketAddrs as _;
    let host = host.trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return private_ip(ip);
    }
    if host.ends_with(".local") || host.ends_with(".lan") || !host.contains('.') {
        return true;
    }
    match (host, port).to_socket_addrs() {
        Ok(addrs) => {
            let addrs: Vec<_> = addrs.collect();
            addrs.is_empty() || addrs.iter().any(|addr| private_ip(addr.ip()))
        }
        Err(_) => true,
    }
}

/// 本机 sshd 的配置目录：Windows 上是 `C:\ProgramData\ssh`，别的是 `/etc/ssh`。
pub fn sshd_dir() -> std::path::PathBuf {
    match cfg!(windows) {
        true => r"C:\ProgramData\ssh".into(),
        false => "/etc/ssh".into(),
    }
}

/// `sshd_config` 里的端口（第一个 `Port`）。
pub fn sshd_port(config: &str) -> Option<u16> {
    config.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some(word), Some(port)) if word.eq_ignore_ascii_case("port") => port.parse().ok(),
            _ => None,
        }
    })
}

/// 本机的 sshd 听的端口：`sshd_config` 里写的，没写或读不了是 22。
pub fn local_sshd_port() -> u16 {
    std::fs::read_to_string(sshd_dir().join("sshd_config"))
        .ok()
        .and_then(|text| sshd_port(&text))
        .unwrap_or(22)
}

/// 这台电脑的名字（手机上列的主机名）。
pub fn computer_name() -> String {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(windows))]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .ok();
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Kuai".to_string())
}

/// 手机的公钥（`phone.list` 的一项）：`authorized_keys` 里带 [`PHONE_MARK`] 的一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    pub name: String,
    /// 公钥（类型和内容，不带注释）
    pub key: String,
    /// 跳板机上的那种（只能转发）
    #[serde(default)]
    pub jump: bool,
}

/// `phone.remove` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remove {
    /// 公钥（类型和内容）
    pub key: String,
}

/// `phone.remove` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    #[serde(default)]
    pub removed: usize,
    /// 同 [`Ticket::elevate`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevate: Option<crate::protocol::Elevate>,
}

/// `pair.wait` 的参数：等 [`Ticket::elevate`]、[`Removed::elevate`] 那件办完；`cancel` 是在 UAC 里取消了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    pub token: String,
    #[serde(default)]
    pub cancel: bool,
}

/// `pair.check` 的回答：这台能不能添加手机（能写 `authorized_keys`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// 不能的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// 登录用的账户
    #[serde(default)]
    pub user: String,
}

/// `ssh.pair.*`、`ssh.phone.*` 的参数：SSH 主机（不装常驻进程）当跳板机，存着它的那台的常驻进程登录
/// 上去读写它的 `authorized_keys`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshJump {
    /// SSH 主机的 id
    pub host: String,
    /// `ssh.pair.start`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    /// `ssh.pair.allow`、`ssh.pair.cancel`：临时密钥的编号（[`Ticket::id`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// `ssh.pair.allow`、`ssh.phone.remove`：手机的公钥
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// `ssh.pair.allow`：手机的名字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `ssh.pair.allow`：手机只许转发到这些地址（`主机:端口`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<String>,
    /// `ssh.pair.probe`：试连的 `主机:端口`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

/// `pair.probe` 的参数：跳板机试连主机的 SSH 端口。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    /// `主机:端口`
    pub address: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 确认码两边算得一样() {
        let key = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTY phone";
        let code = confirm_code("b1", key);
        assert_eq!(code.len(), 4);
        // 注释不算
        assert_eq!(
            code,
            confirm_code("b1", key.trim_end_matches(" phone").trim())
        );
        assert_ne!(code, confirm_code("b2", key));
    }

    #[test]
    fn 二维码读写() {
        let qr = Qr {
            v: QR_VERSION,
            b: "b1".into(),
            k: "AAAA".into(),
            j: None,
            h: vec![QrHost {
                n: "dev".into(),
                a: "example.com".into(),
                p: 22,
                u: "me".into(),
                k: "ssh-ed25519 AAAAC3".into(),
                t: "t1".into(),
            }],
            s: vec!["build".into(), "gpu".into()],
        };
        let text = qr.encode();
        assert!(text.starts_with(QR_PREFIX));
        // 默认端口不写
        assert!(!text.contains("\"p\""));
        assert!(text.contains("\"v\":3"));
        assert_eq!(Qr::decode(&text), Some(qr.clone()));
        assert_eq!(Qr::decode("https://example.com"), None);
        assert!(!Qr::too_new(&text) && !Qr::too_old(&text));
        // 没有经它连接的主机：不写那一项
        let alone = Qr {
            s: Vec::new(),
            ..qr.clone()
        };
        assert!(!alone.encode().contains("\"s\""));
        assert_eq!(Qr::decode(&alone.encode()), Some(alone));
        // 旧版电脑生成的（逐台登录）不读，认得出是旧的；新版的认得出要更新手机
        for old in [1, 2] {
            let text = text.replace("\"v\":3", &format!("\"v\":{old}"));
            assert_eq!(Qr::decode(&text), None);
            assert!(Qr::too_old(&text) && !Qr::too_new(&text));
        }
        let newer = text.replace("\"v\":3", "\"v\":9");
        assert_eq!(Qr::decode(&newer), None);
        assert!(Qr::too_new(&newer) && !Qr::too_old(&newer));
        assert!(!Qr::too_old("https://example.com"));
        let pem =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\ndef\n-----END OPENSSH PRIVATE KEY-----\n";
        assert_eq!(compact_private_key(pem), "abcdef");
    }

    #[test]
    fn 手机的公钥和名字() {
        let blob = "A".repeat(60);
        assert!(phone_key_ok(&format!("ecdsa-sha2-nistp256 {blob}")));
        assert!(phone_key_ok(&format!("ssh-ed25519 {blob} x")));
        assert!(!phone_key_ok(&format!("ssh-rsa {blob}")));
        assert!(!phone_key_ok("ssh-ed25519 abc\"def"));
        assert_eq!(clean_name("Pixel \"9\"\n"), "Pixel 9");
        assert_eq!(clean_name("  "), "phone");
    }
}
