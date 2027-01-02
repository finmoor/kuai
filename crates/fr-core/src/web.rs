//! 网页访问（kuaid 内置的网关）：设置、已登录的浏览器、登录码。各端共用的数据和小工具。

use serde::{Deserialize, Serialize};

/// 默认端口（拨号键盘上的 KUAI）。
pub const DEFAULT_PORT: u16 = 5824;
/// 登录码多久过期（秒）。
pub const CODE_TTL: u64 = 600;
/// 浏览器登录后多久不用就失效（秒）。
pub const SESSION_TTL: u64 = 30 * 24 * 3600;
/// 密码、登录码连续错这么多次以后要等。
pub const MAX_FAILS: u32 = 5;
/// 错满以后等多久（秒）。
pub const LOCK_SECS: u64 = 300;

/// 浏览器不肯连的端口（WHATWG Fetch 标准的 port blocking）。
#[rustfmt::skip]
const BLOCKED: [u16; 82] = [
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103,
    104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513,
    514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720,
    1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
];

/// 浏览器肯不肯连这个端口。
pub fn browsable(port: u16) -> bool {
    !BLOCKED.contains(&port)
}

/// 监听本机一个空着的端口，浏览器肯连的：系统随手给的可能落在不肯连的上面，网页就打不开。
pub fn listen() -> std::io::Result<std::net::TcpListener> {
    loop {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        if browsable(listener.local_addr()?.port()) {
            return Ok(listener);
        }
    }
}

/// `web.get` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub enabled: bool,
    /// 设置的端口
    pub port: u16,
    /// 正在监听的端口（设置的被占用时是换的那个）；没在监听没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listening: Option<u16>,
    /// 开着却没监听上的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 外部地址（经反向代理访问时的 `https://主机名`），没设为空
    #[serde(default)]
    pub origin: String,
    /// 登录用的账号（运行 kuaid 的那个）
    #[serde(default)]
    pub user: String,
    /// 这一版带没带网页（自己编的开发版可能没带）
    #[serde(default)]
    pub bundled: bool,
    /// 开着的时候，常驻进程开不开机启动
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub browsers: Vec<Browser>,
}

/// 一个登录着的浏览器。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browser {
    pub id: String,
    /// 名称（默认照 User-Agent 写的「Chrome · Windows」，可在网页里改）
    pub name: String,
    /// 登录的时间（Unix 秒）
    pub created: u64,
    /// 最近一次用（Unix 秒）
    pub seen: u64,
    /// 到什么时候失效（Unix 秒）
    pub expires: u64,
    /// 现在连着
    #[serde(default)]
    pub online: bool,
}

/// `web.set` 的参数：没给的不变。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// `web.code` 的结果：一次有效的登录码。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    /// 写成 `XXXX-XXXX-XXXX`
    pub code: String,
    /// 到什么时候失效（Unix 秒）
    pub expires: u64,
    /// 带着登录码的地址（`#k=` 后面，不会发给服务器）；没在监听为空
    #[serde(default)]
    pub url: String,
}

/// 登录码用的字符：去掉了容易认错的 0、1、I、O。
const CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// 登录码的位数（每位 5 比特，共 60 比特）。
pub const CODE_LEN: usize = 12;

/// 由随机字节拼出登录码（不带横线）。
pub fn code_from(random: &[u8; CODE_LEN]) -> String {
    (random.iter())
        .map(|byte| CODE_ALPHABET[(byte & 31) as usize] as char)
        .collect()
}

/// 登录码写给人看：四位一组。
pub fn code_shown(code: &str) -> String {
    (code.as_bytes().chunks(4))
        .map(|group| String::from_utf8_lossy(group).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// 人输入的登录码规整成存的写法：去掉横线和空白、转大写。位数、字符不对是 None。
pub fn code_typed(typed: &str) -> Option<String> {
    let code: String = (typed.chars())
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == CODE_LEN && code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)))
        .then_some(code)
}

/// 外部地址规整成 `scheme://主机[:端口]`：只收 http、https，不带路径；空的是清除。不对是 None。
pub fn origin_typed(typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Some(String::new());
    }
    let (scheme, rest) = typed.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']');
    ((scheme == "http" || scheme == "https") && !rest.is_empty() && rest.chars().all(plain))
        .then(|| format!("{scheme}://{}", rest.to_ascii_lowercase()))
}

/// 照 User-Agent 写浏览器的默认名称：「Chrome · Windows」。认不出的部分不写，都认不出是空的。
pub fn browser_name(user_agent: &str) -> String {
    let has = |needle: &str| user_agent.contains(needle);
    // 先认套壳的：Edge、Opera 的 UA 里也有 Chrome，Chrome 的里也有 Safari
    let browser = if has("Edg/") || has("EdgA/") || has("EdgiOS/") {
        "Edge"
    } else if has("OPR/") {
        "Opera"
    } else if has("Firefox/") || has("FxiOS/") {
        "Firefox"
    } else if has("Chrome/") || has("CriOS/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else {
        ""
    };
    let os = if has("iPhone") {
        "iPhone"
    } else if has("iPad") {
        "iPad"
    } else if has("Android") {
        "Android"
    } else if has("Windows") {
        "Windows"
    } else if has("Mac OS X") || has("Macintosh") {
        "macOS"
    } else if has("CrOS") {
        "ChromeOS"
    } else if has("Linux") {
        "Linux"
    } else {
        ""
    };
    [browser, os]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 网页连上来以后能调用的方法：只放网页用得到的。升级（换成别的程序）和关闭常驻进程、到别处的原始中转都
/// 不在里面；重启（`daemon.move`，用它自己这一版重起、会话照留）在：和在终端里敲 `kuai daemon restart` 一样；
/// 存着的密码点了「显示」「复制」才一条条读（`*.secret.show`）；私钥只写不读，导入时密码、私钥留在 kuaid、
/// 导出不带（见 [`params_allowed`]）。能开终端就等于有这个账号的权限，这张表不是沙箱，只是不把凭据和中转
/// 一股脑交给一个网页。
pub fn method_allowed(method: &str) -> bool {
    const EXACT: &[&str] = &[
        "hello",
        "lang.set",
        "ping",
        "cancel",
        "answer",
        "daemon.info",
        "daemon.status",
        "daemon.move",
        "events.subscribe",
        "dir.list",
        "quota.get",
        "quota.reset",
        "models.list",
        "state.get",
        "state.apply",
        crate::folders::BRIEF,
        "programs.status",
        // 设置 › MCP：加的是在主机上运行的命令，和能开终端是一回事。`mcp.open`、`mcp.send` 只给
        // `kuai mcp run`
        crate::mcp::method::LIST,
        crate::mcp::method::SAVE,
        crate::mcp::method::SWITCH,
        crate::mcp::method::RANGE,
        crate::mcp::method::ALLOW,
        crate::mcp::method::REMOVE,
        crate::mcp::method::CHECK,
        crate::mcp::method::ADOPT,
        crate::mcp::method::DROP,
        crate::mcp::method::MEND,
        crate::mcp::method::AGREE,
        crate::mcp::method::RENEW,
        crate::mcp::method::LOGIN,
        crate::mcp::method::LOGIN_DONE,
        crate::mcp::method::LOGOUT,
        crate::mcp::method::CALLBACK,
        crate::mcp::method::CALLBACK_WAIT,
        crate::mcp::method::CALLBACK_STOP,
        // 技能：装的内容 AI 会照着做，和加 MCP 服务是一回事
        crate::skills::method::LIST,
        crate::skills::method::FETCH,
        crate::skills::method::ADD,
        crate::skills::method::SWITCH,
        crate::skills::method::ALLOW,
        crate::skills::method::REMOVE,
        crate::skills::method::ADOPT,
        crate::skills::method::CHECK,
        crate::skills::method::UPDATE,
        crate::skills::method::READ,
        crate::skills::method::DIFF,
        crate::skills::method::DROP,
        crate::skills::method::MEND,
        crate::skills::method::SEEN,
        // 来源
        crate::source::method::LIST,
        crate::source::method::ADD,
        crate::source::method::REMOVE,
        crate::source::method::SET,
        crate::source::method::ITEMS,
        crate::memory::method::LIST,
        crate::memory::method::BOOK,
        crate::memory::method::READ,
        crate::memory::method::SWITCH,
        crate::memory::method::PEERS,
        crate::memory::method::SHARE,
        crate::memory::method::SAVE,
        crate::memory::method::SETTLE,
        crate::memory::method::CHANGE,
        crate::memory::method::IMPORT,
        crate::memory::method::SETUP,
        crate::memory::method::TIDY,
        crate::memory::method::CANCEL,
        crate::memory::method::TIDIED,
        crate::memory::method::UNDO,
        // 管理此主机
        "preset.homes",
        "preset.inspect",
        "autostart.set",
        "web.get",
        "web.set",
        "web.code",
        "web.revoke",
        crate::protocol::method::HOST_PASS,
        crate::protocol::method::HOST_ASK,
        crate::protocol::method::HOST_LEAVE,
        crate::protocol::method::HOST_KEYS,
        crate::protocol::method::HOST_SUCCEED,
        crate::protocol::method::HOST_RENEW,
        crate::protocol::method::HOST_JOIN_START,
        crate::protocol::method::HOST_JOIN_STATE,
        crate::protocol::method::HOST_JOIN_CANCEL,
        crate::protocol::method::HOST_JOIN,
        "host.secret.status",
        "host.secret.show",
        "host.secret.set",
        "host.secret.delete",
        "host.test",
        // 远程页
        "ssh.open",
        "ssh.load",
        "system.watch",
        "system.trend",
        "system.uses",
        "system.end",
        "sync.status",
        "sync.retry",
        "ssh.secret.list",
        "ssh.secret.show",
        "ssh.secret.set",
        "ssh.secret.delete",
        "ssh.key.list",
        "ssh.key.scan",
        "ssh.key.adopt",
        "ssh.key.create",
        "ssh.key.import",
        "ssh.key.install",
        "ssh.key.delete",
        "ssh.forward.start",
        "ssh.forward.stop",
        "ssh.forward.states",
        "ssh.import.scan",
        "ssh.import.read",
        "ssh.import.apply",
        "ssh.export",
        // 添加手机（管理此主机 › 手机）：登记临时密钥、列出、移除手机的公钥。要以管理员身份代写的
        // （Windows 主机上 `pair.wait` 等 UAC）浏览器办不了，不放
        "pair.check",
        "pair.addresses",
        "pair.start",
        "pair.list",
        "pair.answer",
        "pair.cancel",
        "pair.probe",
        "phone.list",
        "phone.remove",
        "ssh.pair.check",
        "ssh.pair.probe",
        "ssh.pair.start",
        "ssh.pair.allow",
        "ssh.pair.cancel",
        "ssh.phone.list",
        "ssh.phone.remove",
    ];
    const PREFIX: &[&str] = &[
        "session.",
        "term.",
        "chat.",
        "archive.",
        "task.",
        "trust.",
        "fs.",
        "drop.",
        "repo.",
        "operation.",
        "worktree.",
        "sftp.",
        // 设置 › 插件：装、启用的是在主机上运行的代码，和能开终端是一回事
        "plugin.",
        // 设置 › 通知：配通知渠道
        "notify.",
        // 写提交说明用哪家程序
        "oneshot.",
    ];
    EXACT.contains(&method) || PREFIX.iter().any(|prefix| method.starts_with(prefix))
}

/// 网页调用时参数也要核对的：导入读出来不带密码、私钥（`secrets`），导出不带密码、Kuai 文件不带私钥
/// （OpenSSH 配置的「密钥」只写私钥文件的路径）。
pub fn params_allowed(method: &str, params: &serde_json::Value) -> bool {
    let on = |key: &str| params.get(key).and_then(|value| value.as_bool()) == Some(true);
    match method {
        "ssh.import.read" => !on("secrets"),
        "ssh.export" => {
            let openssh = params.get("format").and_then(|value| value.as_str()) == Some("openssh");
            !on("passwords") && (openssh || !on("keys"))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 浏览器不肯连的端口() {
        assert!(BLOCKED.is_sorted() && browsable(DEFAULT_PORT));
        for port in [22, 6000, 6666, 10080] {
            assert!(!browsable(port), "{port}");
        }
        for port in [80, 443, 3000, 5173, 8080, 65535] {
            assert!(browsable(port), "{port}");
        }
        assert!(browsable(listen().unwrap().local_addr().unwrap().port()));
    }

    #[test]
    fn 网页导入导出不带密码私钥() {
        use serde_json::json;
        assert!(params_allowed(
            "ssh.import.read",
            &json!({"source": "xshell", "hold": true})
        ));
        assert!(!params_allowed(
            "ssh.import.read",
            &json!({"source": "xshell", "secrets": true})
        ));
        assert!(params_allowed(
            "ssh.export",
            &json!({"format": "kuai", "hosts": ["h1"]})
        ));
        assert!(!params_allowed(
            "ssh.export",
            &json!({"format": "kuai", "passwords": true})
        ));
        assert!(!params_allowed(
            "ssh.export",
            &json!({"format": "kuai", "keys": true})
        ));
        assert!(params_allowed(
            "ssh.export",
            &json!({"format": "openssh", "keys": true})
        ));
        assert!(!params_allowed(
            "ssh.export",
            &json!({"format": "openssh", "passwords": true})
        ));
        assert!(params_allowed("term.input", &json!({})));
    }

    #[test]
    fn 登录码的写法() {
        let code = code_from(&[0, 1, 2, 3, 4, 5, 31, 32, 33, 255, 128, 64]);
        assert_eq!(code, "234567Z23Z22");
        assert_eq!(code_shown(&code), "2345-67Z2-3Z22");
        assert_eq!(
            code_typed(" 2345-67z2 3z22\n").as_deref(),
            Some("234567Z23Z22")
        );
        // 少一位、有不在表里的字符
        assert_eq!(code_typed("2345-67Z2-3Z2"), None);
        assert_eq!(code_typed("2345-67Z2-3Z2O"), None);
    }

    #[test]
    fn 外部地址的写法() {
        assert_eq!(origin_typed("  "), Some(String::new()));
        assert_eq!(
            origin_typed("HTTPS://Kuai.Example.com/").as_deref(),
            Some("https://kuai.example.com")
        );
        assert_eq!(
            origin_typed("http://10.0.0.2:8080").as_deref(),
            Some("http://10.0.0.2:8080")
        );
        assert_eq!(origin_typed("kuai.example.com"), None);
        assert_eq!(origin_typed("ftp://x"), None);
        assert_eq!(origin_typed("https://x/path"), None);
        assert_eq!(origin_typed("https://a b"), None);
    }

    #[test]
    fn 浏览器的默认名称() {
        let chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        assert_eq!(browser_name(chrome), "Chrome · Windows");
        assert_eq!(
            browser_name(&format!("{chrome} Edg/131.0.0.0")),
            "Edge · Windows"
        );
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15";
        assert_eq!(browser_name(safari), "Safari · macOS");
        let ipad = "Mozilla/5.0 (iPad; CPU OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";
        assert_eq!(browser_name(ipad), "Safari · iPad");
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        assert_eq!(browser_name(firefox), "Firefox · Linux");
        assert_eq!(browser_name("curl/8.10"), "");
    }

    #[test]
    fn 网页能调用的方法() {
        for method in [
            "hello",
            "session.list",
            "term.open",
            "chat.send",
            "repo.log",
            "fs.read",
            "ssh.open",
            "system.watch",
            "system.uses",
            "system.end",
            "ssh.secret.set",
            "ssh.secret.show",
            "ssh.secret.list",
            "ssh.key.create",
            "sftp.list",
            "fs.rotate",
            "preset.homes",
            "web.code",
            "host.secret.set",
            "host.test",
            // 参数另外核对（见 params_allowed）
            "ssh.import.read",
            "ssh.import.apply",
            "ssh.export",
            "pair.start",
            "pair.addresses",
            "phone.remove",
            "ssh.pair.start",
            "ssh.phone.list",
            "daemon.move",
            "lang.set",
            "plugin.list",
            "plugin.enable",
            crate::library::method::SHOT,
            "notify.set",
        ] {
            assert!(method_allowed(method), "{method}");
        }
        for method in [
            "daemon.upgrade",
            "daemon.shutdown",
            "ssh.key.read",
            crate::protocol::method::SYNC_EXCHANGE,
            crate::protocol::method::HOST_ENTER,
            crate::protocol::method::HOST_JOIN_TAKE,
            crate::protocol::method::HOST_JOIN_FINISH,
            "sync.vouch",
            "ssh.route",
            "pair.wait",
            "ssh.forward.open",
            "net.open",
            "relay.open",
            "scope.open",
            "bridge.agent",
            "logon.set",
            "git.exec",
            "skill.install",
            crate::mcp::method::OPEN,
            crate::mcp::method::SEND,
            "sessionx",
        ] {
            assert!(!method_allowed(method), "{method}");
        }
    }
}
