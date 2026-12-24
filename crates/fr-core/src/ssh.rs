//! 起 ssh 用的那几样：系统的 ssh 在哪、每次都带的选项、登录一台服务器的选项。
//! 客户端连服务器、kuaid 替客户端连它配置的服务器（见 kuaid 的 `relay`）共用。

use crate::i18n::tr;
use std::path::PathBuf;
use std::process::Command;

/// 每个 ssh 都带的：保活。
///
/// 主机密钥怎么核对不在这里设，照 ssh 自己的规矩和用户的 `~/.ssh/config`：没见过的主机 ssh 会问
/// 一句要不要信任，这句话经 askpass 交给界面，显示指纹让用户确认（见 `askpass::host_key_prompt`）；
/// 记录过的密钥对不上，ssh 直接拒绝。没有人可以问的（`BatchMode=yes`、不许弹窗的连接）这一次连不上。
///
/// 线路卡死（不通也不断，比如无线网掉了）时，连着 30 秒没有回音才算断开、去重连：原来是 15 秒
/// 问一次、4 次没回音，模拟线路上实测 76 秒才发现，这期间终端像冻住了。不能再短：慢线路上
/// 刷屏、传文件时 ssh 通道里可能积着 2 MB，300 KB/s 要 7 秒才轮到回音，太短会误断
pub const KEEP_OPTIONS: &[&str] = &[
    "-o",
    "ServerAliveInterval=10",
    "-o",
    "ServerAliveCountMax=3",
];

/// 经跳板机连接时每个 ssh 都带的：登录成功时打一行「Authenticated to …」，用来看进度
pub const STAGE_OPTIONS: &[&str] = &["-o", "LogLevel=VERBOSE"];

/// 系统的 ssh：Windows 上是 `System32\OpenSSH\ssh.exe`（不用 PATH 里别的，比如 Git 带的那个）。
pub fn program() -> PathBuf {
    // 集成测试里用替身
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("FR_TEST_SSH") {
        return path.into();
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let builtin = PathBuf::from(root).join(r"System32\OpenSSH\ssh.exe");
        if builtin.is_file() {
            return builtin;
        }
    }
    PathBuf::from("ssh")
}

/// 找不到 ssh 时给人看的话。Windows 上 OpenSSH 客户端是「可选功能」，一般都装着，精简过的系统、
/// Windows 沙盒里没有。
pub fn missing() -> &'static str {
    if cfg!(windows) {
        tr("未找到 ssh。请在 Windows 设置的「可选功能」中添加「OpenSSH 客户端」。")
    } else {
        tr("未找到 ssh。请安装 OpenSSH 客户端。")
    }
}

/// Windows 上起进程时不弹出控制台窗口。
pub fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// 登录一台服务器的 ssh 选项：转发 ssh-agent、私钥、密码登录、要密码时怎么问。
/// `askpass`：要密码、口令时有人可以问（设了 askpass 程序），只问一次；没有就只用密钥，要密码直接失败。
/// `key_only`：只用公钥认证，服务器不能在键盘交互认证里问话（自动回答存着的私钥口令的那一次用）。
pub fn login_args(
    identity_file: Option<&str>,
    password_auth: bool,
    key_only: bool,
    forward_agent: bool,
    askpass: bool,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut add = |items: &[&str]| args.extend(items.iter().map(|item| item.to_string()));
    if forward_agent {
        add(&["-A"]);
    }
    if let Some(key) = identity_file {
        // 指定了私钥就只用它，不把 ssh-agent 里的密钥挨个试一遍（试多了服务器会直接断开）
        add(&["-i", key, "-o", "IdentitiesOnly=yes"]);
    }
    if password_auth {
        add(&[
            "-o",
            "PreferredAuthentications=keyboard-interactive,password",
        ]);
    } else if key_only {
        add(&["-o", "PreferredAuthentications=publickey"]);
    }
    match askpass {
        // 密码只问一次：ssh 默认问三次，用户点了取消它还会接着再问两次。输错了点「重试」重连
        true => add(&["-o", "NumberOfPasswordPrompts=1"]),
        false => add(&["-o", "BatchMode=yes"]),
    }
    args
}

/// `~/.ssh/config` 里写的主机别名（`Host` 后面的名字，带通配符、取反的不算），按出现的先后，
/// 不重复。添加主机时可以直接选：ssh 照它的设置连（地址、端口、用户名、私钥都在那里）。
pub fn config_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // `Host a b`，也可以写成 `Host=a`；关键字不分大小写
        let Some((key, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        if !key.eq_ignore_ascii_case("host") {
            continue;
        }
        for name in rest
            .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
            .split_whitespace()
        {
            let name = name.trim_matches('"');
            if name.is_empty() || name.contains(['*', '?', '!']) || hosts.iter().any(|h| h == name)
            {
                continue;
            }
            hosts.push(name.to_string());
        }
    }
    hosts
}

/// 通配符对不对得上：`*` 是任意多个字，`?` 是一个字。`~/.ssh/config` 的 `Host`、`Include` 用。
pub fn wild(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    // 记下最近一个 `*` 和它吃到哪了，对不上就让它多吃一个字
    let (mut p, mut t, mut star, mut mark) = (0, 0, None, 0);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(at) = star {
            p = at + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// 设置文件的一行拆成关键字（小写）和后面的值：`Key value`、`Key=value` 都认；空行、注释是 None。
fn config_line(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let split = line.split_once(|c: char| c.is_whitespace() || c == '=');
    let (key, rest) = split.unwrap_or((line, ""));
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some((key.to_ascii_lowercase(), rest))
}

/// 这一行是 `Include` 的话，它后面写的那些路径。
pub fn config_include(line: &str) -> Option<Vec<String>> {
    let (key, rest) = config_line(line)?;
    let paths = rest.split_whitespace().map(|path| path.trim_matches('"'));
    (key == "include").then(|| paths.map(str::to_string).collect())
}

/// `~/.ssh/config` 里写的一台主机：照这份设置连它时的各项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigHost {
    pub alias: String,
    /// `HostName`；没写、和别名一样的是 None
    pub host: Option<String>,
    pub user: Option<String>,
    /// 不是 22 的端口
    pub port: Option<u16>,
    /// `IdentityFile`，按写的先后
    pub identity: Vec<String>,
    /// `ProxyJump`（`none` 不算）
    pub jump: Option<String>,
    /// 写了 `ProxyCommand`（`none` 不算）
    pub proxy_command: bool,
    /// `LocalForward`、`RemoteForward`、`DynamicForward`：关键字（小写）和后面写的
    pub forwards: Vec<(String, String)>,
}

/// `~/.ssh/config` 里写的各台主机（[`config_hosts`] 的那些别名），连同照这份设置连它时的各项：
/// 只取一个值的用最先写的、对得上这个别名的那一段里的；`IdentityFile`、转发是各段的都算。
/// `Match` 里写的不算。
pub fn config_entries(text: &str) -> Vec<ConfigHost> {
    // 一段：`Host` 后面的那些名字、这一段里的设置。开头没有 `Host` 的几行对谁都算
    type Block = (Vec<String>, Vec<(String, String)>);
    let mut blocks: Vec<Block> = vec![(vec!["*".to_string()], Vec::new())];
    for line in text.lines() {
        let Some((key, rest)) = config_line(line) else {
            continue;
        };
        match key.as_str() {
            "host" => {
                let names = rest.split_whitespace().map(|name| name.trim_matches('"'));
                blocks.push((names.map(str::to_string).collect(), Vec::new()));
            }
            // 条件认不了：这一段对谁都不算
            "match" => blocks.push((Vec::new(), Vec::new())),
            _ => {
                if let Some((_, options)) = blocks.last_mut() {
                    options.push((key, rest.trim().trim_matches('"').to_string()));
                }
            }
        }
    }
    let applies = |names: &[String], alias: &str| {
        let (mut hit, mut barred) = (false, false);
        for name in names {
            match name.strip_prefix('!') {
                Some(not) => barred |= wild(not, alias),
                None => hit |= wild(name, alias),
            }
        }
        hit && !barred
    };
    let hosts = config_hosts(text).into_iter().map(|alias| {
        let mine: Vec<&(String, String)> = (blocks.iter())
            .filter(|(names, _)| applies(names, &alias))
            .flat_map(|(_, options)| options)
            .collect();
        let first = |key: &str| {
            let mut named = mine.iter().filter(|(name, _)| name == key);
            named.next().map(|(_, value)| value.clone())
        };
        let all = |key: &str| -> Vec<String> {
            let named = mine.iter().filter(|(name, _)| name == key);
            named.map(|(_, value)| value.clone()).collect()
        };
        let set = |value: Option<String>| value.filter(|value| !value.eq_ignore_ascii_case("none"));
        let host = first("hostname").map(|name| name.replace("%h", &alias));
        let forwards = mine.iter().filter(|(name, _)| {
            matches!(
                name.as_str(),
                "localforward" | "remoteforward" | "dynamicforward"
            )
        });
        ConfigHost {
            host: host.filter(|name| *name != alias),
            user: first("user"),
            port: (first("port").and_then(|port| port.parse().ok())).filter(|port| *port != 22),
            identity: all("identityfile"),
            jump: set(first("proxyjump")),
            proxy_command: set(first("proxycommand")).is_some(),
            forwards: forwards
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            alias,
        }
    });
    hosts.collect()
}

/// 读本机用户的 `~/.ssh/config`，见 [`config_hosts`]。没有这个文件是空的。
pub fn user_config_hosts() -> Vec<String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let Some(home) = home else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    std::fs::read_to_string(path)
        .map(|text| config_hosts(&text))
        .unwrap_or_default()
}

/// ssh 的标准错误（带 [`STAGE_OPTIONS`]，经跳板机时各层的写在一起）里登录上了几台。
pub fn authenticated(log: &str) -> usize {
    log.lines()
        .filter(|line| line.trim_start().starts_with("Authenticated to "))
        .count()
}

/// 日志里 ssh 自己例行写的（传输统计、登录成功、版本、调试）以外的那些行。
pub fn said(log: &str) -> impl DoubleEndedIterator<Item = &str> {
    const NOISE: [&str; 7] = [
        crate::askpass::SAID,
        "Authenticated to ",
        "Transferred: ",
        "Bytes per second: ",
        "OpenSSH_",
        "debug",
        "Warning: Permanently added ",
    ];
    (log.lines().map(str::trim))
        .filter(|line| !line.is_empty() && !NOISE.iter().any(|noise| line.starts_with(noise)))
}

/// 登录上了，但从那台连不过去（转发的目标不通）：最后一次的原因。
pub fn refused(log: &str) -> Option<&str> {
    let (_, reason) = log.trim_end().rsplit_once(": open failed: ")?;
    let line = reason.lines().next()?.trim();
    Some(line.strip_prefix("connect failed: ").unwrap_or(line))
}

/// ssh 的标准错误里报的那句错；没有是 None。传输统计、登录成功、版本、调试的那些行不算。经跳板机时
/// 只看最先断的那一台断开之前的（[`crate::hop::FAILED`]）：后面几层是跟着断的。密码没取到的
/// （[`crate::askpass::told`]），是那个原因：ssh 只会说登录被拒绝。
pub fn failure(log: &str) -> Option<String> {
    let mut lines = reasons(log);
    let last = lines.next();
    if last.is_none_or(refuses)
        && let Some(why) = crate::askpass::told(first_down(log))
    {
        return Some(why.to_string());
    }
    let last = last?;
    // 跳板机转接不过去：前一句才是原因（channel 0: open failed: …）
    let reason = match last == "stdio forwarding failed" {
        true => lines.next().unwrap_or(last),
        false => last,
    };
    Some(reason.to_string())
}

/// 最先断的那一台断开之前的日志：后面几层是跟着断的。
fn first_down(log: &str) -> &str {
    &log[..log.find(crate::hop::FAILED).unwrap_or(log.len())]
}

/// 最先断的那一台说的，从后往前。跳板机写在 `~/.ssh/config` 里的由 ssh 自己起，没有
/// [`crate::hop::FAILED`] 那一行：它断了，外面这层跟着说的不算，除非只有这些。
fn reasons(log: &str) -> impl Iterator<Item = &str> {
    let lines: Vec<&str> = said(first_down(log)).collect();
    let mut end = lines.len();
    if (lines.last()).is_some_and(|line| line.contains("UNKNOWN port 65535")) {
        end -= 1;
        while end > 0 && lines[end - 1].starts_with("kex_exchange_identification: ") {
            end -= 1;
        }
    }
    let count = if end == 0 { lines.len() } else { end };
    lines.into_iter().take(count).rev()
}

/// 同 [`failure`]，但是 ssh 自己最后说的那句原话：看再试有没有用的照它。没说什么是空的。
pub fn last_said(log: &str) -> &str {
    reasons(log).next().unwrap_or_default()
}

/// 本机的端口被别的程序占着，转发监听不了。
pub fn port_taken(log: &str) -> bool {
    first_down(log).to_lowercase().contains("already in use")
}

/// ssh 说主机不让登录：密钥、密码不对（Permission denied），试的密钥太多、超过了主机的上限
/// （Too many authentication failures：ssh-agent 里的密钥多于 MaxAuthTries 时主机直接断开，不说
/// Permission denied），或者能用的认证方式都试完了。再试也一样，一直试还会被当成在猜密码。
pub fn refuses(log: &str) -> bool {
    log.contains("Permission denied")
        || log.contains("Too many authentication failures")
        || log.contains("No more authentication methods")
}

/// ssh 的目标里没写用户名时补上 `user`（分组的默认用户名）；写了的原样返回。
pub fn with_user(destination: &str, user: &str) -> String {
    let (scheme, rest) = match destination.strip_prefix("ssh://") {
        Some(rest) => ("ssh://", rest),
        None => ("", destination),
    };
    let user = user.trim();
    if user.is_empty() || rest.contains('@') {
        return destination.to_string();
    }
    format!("{scheme}{user}@{rest}")
}

/// 本机的用户名：ssh 目标里不写用户名时 ssh 用它（`~/.ssh/config` 里给了的除外）。
pub fn local_user() -> String {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default()
}

/// ssh 目标拆开的三段；没有的那段是空串。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    /// 主机名、IP，或者 `~/.ssh/config` 里的主机别名
    pub host: String,
    pub user: String,
    pub port: String,
}

impl Target {
    /// 拆开 `host`、`user@host`、`ssh://user@host:port`；`host:端口`、`[IPv6]:端口` 也认。
    pub fn parse(destination: &str) -> Target {
        let text = destination.trim();
        let rest = text
            .strip_prefix("ssh://")
            .map_or(text, |rest| rest.trim_end_matches('/'));
        // 用户名里可以有 @（比如域账号），以最后一个为界
        let (user, rest) = rest.rsplit_once('@').unwrap_or(("", rest));
        let (host, port) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((host, tail)) => (host, tail.strip_prefix(':').unwrap_or("")),
            None => match rest.rsplit_once(':') {
                // 只有一个冒号、后面全是数字才是端口；冒号多的是不带方括号的 IPv6 地址
                Some((host, port))
                    if !host.contains(':')
                        && !port.is_empty()
                        && port.chars().all(|c| c.is_ascii_digit()) =>
                {
                    (host, port)
                }
                _ => (rest, ""),
            },
        };
        Target {
            host: host.to_string(),
            user: user.to_string(),
            port: port.to_string(),
        }
    }

    /// 地址里有没有 [`Self::parse`] 解释不了、会悄悄丢掉或者原样交给 ssh 的部分：方括号后面跟的
    /// 不是「:端口」、只有左方括号、一个冒号后面不是端口、主机名里有空白，或者主机名不是
    /// [`Self::plain_host`]。表单保存和测试连接前拿它校验，免得填错的地址被改成另一个目标。
    pub fn well_formed(destination: &str) -> bool {
        let text = destination.trim();
        let rest = text
            .strip_prefix("ssh://")
            .map_or(text, |rest| rest.trim_end_matches('/'));
        let (_, rest) = rest.rsplit_once('@').unwrap_or(("", rest));
        let port = |port: &str| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit());
        if rest.chars().any(char::is_whitespace) {
            return false;
        }
        let shape = match rest.strip_prefix('[') {
            Some(inner) => inner.split_once(']').is_some_and(|(host, tail)| {
                !host.is_empty() && (tail.is_empty() || tail.strip_prefix(':').is_some_and(port))
            }),
            None if rest.contains(']') => false,
            // 只有一个冒号：后面得是端口；冒号多的是不带方括号的 IPv6 地址
            None => match rest.split_once(':') {
                Some((_, tail)) if !tail.contains(':') => port(tail),
                _ => true,
            },
        };
        shape && Self::plain_host(&Self::parse(text).host)
    }

    /// 主机名能不能原样交给 ssh：经跳板机时它是 `ProxyCommand` 里的 `%h`，ssh 把它拼进一条交给
    /// shell（Windows 上是 cmd）执行的命令。只认字母、数字（含 ssh 配置里起的中文别名）和 `.`、`-`、
    /// `_`、`:`（IPv6），开头不能是 `-`。
    pub fn plain_host(host: &str) -> bool {
        !host.is_empty()
            && !host.starts_with('-')
            && host
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    }

    /// `user@host:port`，没有的段不写。VS Code 的 Remote-SSH 认这种写法。
    pub fn authority(&self) -> String {
        let mut text = String::new();
        if !self.user.is_empty() {
            text.push_str(&self.user);
            text.push('@');
        }
        if self.port.is_empty() {
            text.push_str(&self.host);
        } else if self.host.contains(':') {
            text.push_str(&format!("[{}]:{}", self.host, self.port));
        } else {
            text.push_str(&format!("{}:{}", self.host, self.port));
        }
        text
    }

    /// 拼成交给 ssh 的目标：有端口的写成 `ssh://…`（ssh 只在这种写法里认端口）。
    pub fn compose(&self) -> String {
        if self.port.is_empty() {
            self.authority()
        } else {
            format!("ssh://{}", self.authority())
        }
    }

    /// 端口是不是 1～65535 的数字。
    pub fn port_ok(&self) -> bool {
        self.port.parse::<u16>().is_ok_and(|port| port > 0)
    }

    /// 没起名字的主机叫什么：主机地址，不是默认端口的带上端口（同一个地址上的几台分得开）。
    pub fn default_name(&self) -> String {
        if self.port.is_empty() || self.port == "22" {
            self.host.clone()
        } else if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 没起名字的主机按地址和端口叫() {
        for (text, name) in [
            ("root@192.0.2.8", "192.0.2.8"),
            ("root@192.0.2.8:22", "192.0.2.8"),
            ("nobody@127.0.0.1:2", "127.0.0.1:2"),
            ("ssh://u@[2001:db8::1]:2222", "[2001:db8::1]:2222"),
        ] {
            assert_eq!(Target::parse(text).default_name(), name, "{text}");
        }
    }

    #[test]
    fn ssh目标拆开再拼回去() {
        let target = |host: &str, user: &str, port: &str| Target {
            host: host.into(),
            user: user.into(),
            port: port.into(),
        };
        for (text, parts) in [
            ("dev", target("dev", "", "")),
            ("root@192.0.2.8", target("192.0.2.8", "root", "")),
            (
                "ssh://root@192.0.2.8:2222",
                target("192.0.2.8", "root", "2222"),
            ),
            (
                "ssh://git.example.com:2222",
                target("git.example.com", "", "2222"),
            ),
            (
                "u@corp.example.com@bastion",
                target("bastion", "u@corp.example.com", ""),
            ),
            (
                "ssh://u@[2001:db8::1]:2222",
                target("2001:db8::1", "u", "2222"),
            ),
            ("u@2001:db8::1", target("2001:db8::1", "u", "")),
        ] {
            assert_eq!(Target::parse(text), parts, "{text}");
            assert_eq!(parts.compose(), text, "{text}");
        }
        // 这几种写法也认，拼回去是规范的写法
        assert_eq!(Target::parse(" ssh://dev/ "), target("dev", "", ""));
        assert_eq!(Target::parse("dev:2200"), target("dev", "", "2200"));
        assert_eq!(target("dev", "", "2200").compose(), "ssh://dev:2200");
        // Remote-SSH 用的写法不带 ssh://
        assert_eq!(target("dev", "root", "2200").authority(), "root@dev:2200");

        for good in [
            "dev",
            "u@dev:2200",
            "ssh://u@[2001:db8::1]:2222",
            "[::1]",
            "u@2001:db8::1",
            "dev_01.example.com",
            "开发机",
        ] {
            assert!(Target::well_formed(good), "{good}");
        }
        // 方括号后面多了东西、只有左方括号、一个冒号后面不是端口、有空格：parse 会丢掉或者原样交给 ssh
        for bad in [
            "[::1]xyz", "[::1]:", "[::1", "::1]", "dev:abc", "dev:", "my host",
        ] {
            assert!(!Target::well_formed(bad), "{bad}");
        }
        // 主机名里有 shell 的元字符：经跳板机时会被 ProxyCommand 当命令执行
        for bad in [
            "root@host;calc",
            "u@a&b",
            "u@$(id)",
            "u@`id`",
            "u@h|x",
            "u@-oProxyCommand=x",
            "u@h%x",
            "u@",
        ] {
            assert!(!Target::well_formed(bad), "{bad}");
        }

        assert!(target("dev", "", "22").port_ok());
        assert!(target("dev", "", "65535").port_ok());
        for bad in ["", "0", "65536", "22a", "-1"] {
            assert!(!target("dev", "", bad).port_ok(), "{bad}");
        }
    }

    #[test]
    fn 私钥和密码登录变成_ssh_的选项() {
        let has = |args: &[String], what: &str| args.iter().any(|arg| arg == what);
        let plain = login_args(None, false, false, false, true);
        assert_eq!(plain, ["-o", "NumberOfPasswordPrompts=1"]);
        let key = login_args(Some("C:/keys/id"), false, false, true, true);
        assert!(has(&key, "-A") && has(&key, "IdentitiesOnly=yes"));
        let at = key.iter().position(|arg| arg == "-i").unwrap();
        assert_eq!(key[at + 1], "C:/keys/id");
        // 自动回答存着的私钥口令的那一次：只用公钥
        let key_only = login_args(Some("C:/keys/id"), false, true, false, true);
        assert!(has(&key_only, "PreferredAuthentications=publickey"));
        let password = login_args(None, true, false, false, false);
        assert!(has(
            &password,
            "PreferredAuthentications=keyboard-interactive,password"
        ));
        // 没有人可以问：要密码就直接失败，不卡着等
        assert!(has(&password, "BatchMode=yes"));
    }

    #[test]
    fn 从日志里看登录上没有_最后报的什么错() {
        let ok = "OpenSSH_9.6p1 Ubuntu-3ubuntu13.5, OpenSSL 3.0.13 30 Jan 2024\r\n\
                  Authenticated to 203.0.113.10 ([203.0.113.10]:22) using \"publickey\".\r\n";
        assert_eq!(authenticated(ok), 1);
        assert_eq!(failure(ok), None);
        let lost = format!(
            "{ok}Timeout, server 203.0.113.10 not responding.\r\n\
             Transferred: sent 3044, received 2912 bytes, in 4.5 seconds\r\n\
             Bytes per second: sent 673.0, received 643.8\r\n"
        );
        assert_eq!(
            failure(&lost).as_deref(),
            Some("Timeout, server 203.0.113.10 not responding.")
        );
        let refused = "ssh: connect to host 203.0.113.10 port 22: Connection timed out\n";
        assert_eq!(authenticated(refused), 0);
        assert_eq!(
            failure(refused).as_deref(),
            Some("ssh: connect to host 203.0.113.10 port 22: Connection timed out")
        );
        assert_eq!(failure(""), None);
        // 经跳板机：跳板机登录上了，目标主机拒绝；跳板机那层跟着断时报的不算
        let jumped = "Authenticated to 198.51.100.7 ([198.51.100.7]:22) using \"publickey\".\n\
                      dba@203.0.113.20: Permission denied (publickey).\n\
                      KUAI-HOP-FAILED 0\n\
                      Connection closed by UNKNOWN port 65535\n";
        let closed = "Authenticated to 198.51.100.7 ([198.51.100.7]:22) using \"publickey\".\n\
                      channel 0: open failed: connect failed: Connection refused\n\
                      stdio forwarding failed\nKUAI-HOP-FAILED 0\n";
        assert_eq!(
            failure(closed).as_deref(),
            Some("channel 0: open failed: connect failed: Connection refused")
        );
        assert_eq!(super::refused(closed), Some("Connection refused"));
        assert_eq!(super::refused(jumped), None);
        assert_eq!(
            failure("stdio forwarding failed\n").as_deref(),
            Some("stdio forwarding failed")
        );
        assert_eq!(authenticated(jumped), 1);
        assert_eq!(
            failure(jumped).as_deref(),
            Some("dba@203.0.113.20: Permission denied (publickey).")
        );
        // `~/.ssh/config` 里配的跳板机由 ssh 自己起，没有那一行标记
        let own = "ops@198.51.100.7: Permission denied (publickey,password).\r\n\
                   kex_exchange_identification: Connection closed by remote host\r\n\
                   Connection closed by UNKNOWN port 65535\r\n";
        assert_eq!(
            failure(own).as_deref(),
            Some("ops@198.51.100.7: Permission denied (publickey,password).")
        );
        assert!(refuses(last_said(own)));
        let only = "Connection closed by UNKNOWN port 65535\n";
        assert_eq!(failure(only).as_deref(), Some(only.trim()));
    }

    #[test]
    fn 目标里没写用户名才补() {
        assert_eq!(with_user("203.0.113.10", "deploy"), "deploy@203.0.113.10");
        assert_eq!(
            with_user("ssh://203.0.113.10:2222", " deploy "),
            "ssh://deploy@203.0.113.10:2222"
        );
        assert_eq!(with_user("ops@203.0.113.10", "deploy"), "ops@203.0.113.10");
        assert_eq!(with_user("ssh://ops@h:22", "deploy"), "ssh://ops@h:22");
        assert_eq!(with_user("h", " "), "h");
    }

    #[test]
    fn 通配符() {
        assert!(super::wild("*", ""));
        assert!(super::wild("web-*", "web-01"));
        assert!(super::wild("*.example.com", "a.b.example.com"));
        assert!(super::wild("db?", "db1"));
        assert!(super::wild("a*b*c", "axxbyybzc"));
        assert!(!super::wild("db?", "db"));
        assert!(!super::wild("web-*", "db-01"));
        assert!(!super::wild("a*b", "axxbc"));
    }

    #[test]
    fn ssh_config_里各台主机的地址_用户名_端口() {
        let text = [
            "User everyone",
            "Host web prod-web",
            "  HostName 203.0.113.7",
            "  Port 2222",
            "  User deploy",
            "Host db-*",
            "  User postgres",
            "Host db-1",
            "  HostName=198.51.100.5",
            "  User ignored",
            "Host * !bare",
            "  Port 2200",
            "Match host bare",
            "  User nobody",
            "Host bare",
            "  hostname %h.example.com",
            "  Port 22",
            "Include conf.d/*",
        ]
        .join("\n");
        let hosts = super::config_entries(&text);
        let brief: Vec<String> = (hosts.iter())
            .map(|host| {
                let name = host.host.as_deref().unwrap_or("-");
                let user = host.user.as_deref().unwrap_or("-");
                format!("{} {name} {user} {}", host.alias, host.port.unwrap_or(22))
            })
            .collect();
        assert_eq!(
            brief,
            [
                // 开头没有 Host 的那一行最先写，用户名用它
                "web 203.0.113.7 everyone 2222",
                "prod-web 203.0.113.7 everyone 2222",
                "db-1 198.51.100.5 everyone 2200",
                "bare bare.example.com everyone 22",
            ]
        );
        assert_eq!(
            super::config_include(" include  conf.d/*  \"~/.orbstack/ssh/config\""),
            Some(vec!["conf.d/*".into(), "~/.orbstack/ssh/config".into()])
        );
        assert_eq!(super::config_include("Host include"), None);
    }

    #[test]
    fn ssh_config_里的私钥_跳板_转发() {
        let text = [
            "IdentityFile ~/.ssh/id_ed25519",
            "Host web",
            "  HostName 203.0.113.7",
            "  IdentityFile \"~/.ssh/web key\"",
            "  ProxyJump bastion",
            "  LocalForward 5432 127.0.0.1:5432",
            "  DynamicForward 1080",
            "Host db",
            "  ProxyJump none",
            "  ProxyCommand ssh -W %h:%p gw",
            "Host *",
            "  RemoteForward 9000 localhost:9000",
        ]
        .join("\n");
        let hosts = super::config_entries(&text);
        let web = &hosts[0];
        assert_eq!(web.identity, ["~/.ssh/id_ed25519", "~/.ssh/web key"]);
        assert_eq!(
            (web.jump.as_deref(), web.proxy_command),
            (Some("bastion"), false)
        );
        let forwards: Vec<(&str, &str)> = (web.forwards.iter())
            .map(|(kind, spec)| (kind.as_str(), spec.as_str()))
            .collect();
        assert_eq!(
            forwards,
            [
                ("localforward", "5432 127.0.0.1:5432"),
                ("dynamicforward", "1080"),
                ("remoteforward", "9000 localhost:9000")
            ]
        );
        // 写的 none 不算
        let db = &hosts[1];
        assert_eq!((db.jump.as_deref(), db.proxy_command), (None, true));
    }

    #[test]
    fn 读出_ssh_config_里的主机别名() {
        let text = [
            "Host dev-vps",
            "  HostName 203.0.113.8",
            "  User root",
            "",
            "Host *.internal !bastion",
            "Host=gpu box2 \"quoted\"",
            "host dev-vps",
            "  # Host commented",
            "Match host x",
        ]
        .join("\n");
        assert_eq!(
            super::config_hosts(&text),
            ["dev-vps", "gpu", "box2", "quoted"]
        );
        assert!(super::config_hosts("").is_empty());
    }
}
