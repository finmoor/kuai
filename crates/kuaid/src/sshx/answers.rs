//! SSH 会话的 ssh 要密码、口令、确认主机密钥时怎么答。
//!
//! 每个 ssh（目标主机的、各台跳板机的）各有一个 askpass 的标记，登记在这里：存着的密码或口令自动
//! 回答一次（问的正是存的那一种才答），别的提问（主机密钥、答错了再问、验证码）交给发起的客户端。
//! 连名单里的主机（[`crate::dial`]）、替别的电脑转接（[`crate::relay`]）的 ssh 也在这里登记。
//!
//! 没保存密码的主机：客户端输入过（弹框里答的、随请求带来的）、登录上了的那个留在内存里（[`TYPED`]），
//! 它连着的期间再连这台主机（再开终端、开「文件」）不再问。
//!
//! `~/.ssh/config` 里给主机写了跳板机的，替它转接的 ssh 是它自己起的，带着同一个标记来问：存着的只答
//! 这台自己问的（[`direct`]），跳板机问的照它的名字问人，不把这台的密码发给它。

use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use fr_core::askpass::{PromptKind, host_key_prompt, prompt_kind};
use fr_core::secrets::SecretRef;
use fr_core::ssh::{self, Target};

/// 标记的开头：和客户端连接的标记（`c<连接号>`）分开
const PREFIX: &str = "ssh-";

struct Entry {
    /// 发起的客户端的连接号
    conn: u64,
    /// 引起这次连接的请求的编号（提问里带上，客户端知道是哪一次在问）；不知道是 0
    request: u64,
    /// 是哪台主机的
    host: String,
    secret: Option<String>,
    /// 存的是哪一种
    kind: PromptKind,
    /// 用存着的答过几次
    used: u8,
    /// 存着的答不了时问不问客户端（客户端在后台自己重连时不问，直接失败）
    ask: bool,
    /// 客户端这次答的密码、口令：登录上了才记下（见 [`confirm`]）
    typed: Option<String>,
    /// 已经问过客户端哪几种（密码、口令）、各是谁问的：同样的再问就是上次答错了
    asked: Vec<(PromptKind, Who)>,
    /// 撤掉了（ssh 结束了）：还在取密码的不等了
    stopped: Arc<AtomicBool>,
    /// 这个 ssh 自己照 `~/.ssh/config` 去连的目标；怎么连由 kuaid 给的没有
    direct: Option<Arc<Direct>>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// 是谁在问。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Who {
    /// 要连的这台
    Own,
    /// 配置里的跳板机：`用户@主机`
    Jump(String),
    /// 解的是另一把私钥：它的文件名
    Key(String),
    /// 看不出来
    Unknown,
}

/// 照 `~/.ssh/config` 去连的目标，配置里带不带跳板机：问到了才看。
struct Direct {
    destination: String,
    /// 给它指定的私钥文件
    key: Option<String>,
    own: OnceLock<Option<Own>>,
}

/// 配置里带跳板机的目标，它自己问话时写的名字、用的私钥。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Own {
    user: String,
    host: String,
    /// 私钥的文件名：指定了的只有它，不然是配置里的（没配是 ssh 默认的那几个）
    keys: Vec<String>,
    /// 有一台跳板机和它同名（都是 `root@localhost` 这样）：看提示分不出是谁
    alike: bool,
}

/// 提示里写着是谁问的：`(用户@主机) …`、`用户@主机's password:`。8.5 以前的 OpenSSH 转述服务器的问话时
/// 不写。
fn speaker(prompt: &str) -> Option<(&str, &str)> {
    let prompt = prompt.trim();
    let who = match prompt.strip_prefix('(') {
        Some(rest) => rest.split_once(')')?.0,
        None => prompt.strip_suffix("'s password:")?,
    };
    who.rsplit_once('@')
}

/// ssh 解私钥时问的那一句里，私钥的文件名。
fn key_name(prompt: &str) -> Option<&str> {
    let path = (prompt.trim_start()).strip_prefix("Enter passphrase for key '")?;
    Some(file_name(&path[..path.rfind('\'')?]))
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

impl Own {
    /// `config_of` 给出一个目标的 `ssh -G`。没配跳板机的是 None。
    fn read(
        (destination, key): (&str, Option<&str>),
        config_of: &dyn Fn(&str) -> Option<String>,
    ) -> Option<Own> {
        let config = config_of(destination).filter(|config| super::route::proxied(config))?;
        let keys = match key {
            Some(key) => vec![file_name(key).to_string()],
            None => (config.lines())
                .filter_map(|line| line.strip_prefix("identityfile "))
                .map(|path| file_name(path.trim()).to_string())
                .collect(),
        };
        let mut own = Own {
            user: field(&config, "user")?.to_string(),
            host: shown_host(&config)?.to_string(),
            keys,
            alike: false,
        };
        // 跳板机自己也可能配着跳板机，一台台看过去
        let mut next = vec![config];
        for _ in 0..8 {
            let Some(config) = next.pop() else { break };
            for jump in (field(&config, "proxyjump").unwrap_or_default()).split(',') {
                let to = Target::parse(jump);
                if to.host.is_empty() || to.host == "none" {
                    continue;
                }
                let Some(config) = config_of(&ssh::with_user(&to.host, &to.user)) else {
                    continue;
                };
                own.alike |= field(&config, "user").is_some_and(|user| own.user == user)
                    && shown_host(&config).is_some_and(|host| own.host.eq_ignore_ascii_case(host));
                next.push(config);
            }
        }
        Some(own)
    }

    /// `prompt` 是谁问的。
    fn who(&self, prompt: &str) -> Who {
        if let Some(key) = host_key_prompt(prompt) {
            let host = key.host.trim_start_matches('[');
            let host = host.split_once("]:").map_or(host, |(host, _)| host);
            return match self.host.eq_ignore_ascii_case(host) {
                true => Who::Own,
                false => Who::Unknown,
            };
        }
        // 口令只在这台电脑上解私钥用，不发给谁：文件名对得上就算
        if let Some(name) = key_name(prompt) {
            return match self.keys.iter().any(|key| key.eq_ignore_ascii_case(name)) {
                true => Who::Own,
                false => Who::Key(name.to_string()),
            };
        }
        let Some((user, host)) = speaker(prompt) else {
            return Who::Unknown;
        };
        // 旧版 ssh 把用户名截到 30 个字
        let cut: String = self.user.chars().take(30).collect();
        let named = user == self.user || user == cut;
        match named && self.host.eq_ignore_ascii_case(host) {
            true if self.alike => Who::Unknown,
            true => Who::Own,
            false => Who::Jump(format!("{user}@{host}")),
        }
    }
}

/// `ssh -G` 输出里的一项。
fn field<'a>(config: &'a str, name: &str) -> Option<&'a str> {
    (config.lines()).find_map(|line| Some(line.strip_prefix(name)?.strip_prefix(' ')?.trim()))
}

/// ssh 在提示里写的主机名：设了 HostKeyAlias 的是它，不然是地址。
fn shown_host(config: &str) -> Option<&str> {
    (field(config, "hostkeyalias").filter(|alias| *alias != "none"))
        .or_else(|| field(config, "hostname"))
}

/// `ssh -G`：照这台的 ssh 配置解析一个目标。
fn config_of(destination: &str) -> Option<String> {
    let mut cmd = Command::new(ssh::program());
    cmd.args(["-G", "--", destination])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    ssh::no_window(&mut cmd);
    let out = cmd.output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

static ENTRIES: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Mutex::default);

/// 客户端连着的期间输入过、并且登录上了的密码和口令，按（连接号，主机 id）记，只在内存里；
/// 客户端断开就清掉（[`drop_conn`]）。和 [`ENTRIES`] 一起锁时先锁那个。
static TYPED: LazyLock<Mutex<HashMap<(u64, String), String>>> = LazyLock::new(Mutex::default);

/// 正在生成密钥的 ssh-keygen 要设的新口令，按标记（见 [`register_keygen`]）。
static KEYGEN: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// 登记一个生成密钥的 ssh-keygen：它问新口令（两遍）时答 `passphrase`，别的不答。口令不放进
/// ssh-keygen 的参数：同一台电脑上别的用户看得到进程的命令行。返回要设到它的环境变量
/// `FR_ASKPASS_TAG` 上的标记，用完撤掉（[`forget`]）。
pub fn register_keygen(passphrase: &str) -> String {
    let tag = format!("{PREFIX}{}", fr_core::askpass::random_token());
    (KEYGEN.locked()).insert(tag.clone(), passphrase.to_string());
    tag
}

/// ssh-keygen 问的是不是新口令（`Enter passphrase (empty for no passphrase):`，新版带路径；
/// 第二遍 `Enter same passphrase again:`）。
fn asks_new_passphrase(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    prompt.starts_with("Enter same passphrase again")
        || (prompt.starts_with("Enter passphrase") && prompt.contains("empty for no passphrase"))
}

fn is_ref(secret: &str) -> bool {
    SecretRef::read(secret).is_some()
}

/// 连 `host` 用的密码、口令：存着的（`saved`），没有就是这个客户端连着的期间输入过的。存的是引用的，
/// 连着的期间取过的先用，不再取一遍。
pub fn known(conn: u64, host: &str, saved: Option<String>) -> Option<String> {
    let typed = || TYPED.locked().get(&(conn, host.to_string())).cloned();
    match saved {
        Some(saved) if is_ref(&saved) => Some(typed().unwrap_or(saved)),
        Some(saved) => Some(saved),
        None => typed(),
    }
}

/// `prompt` 问的是不是 `kind` 这一种。私钥口令只认 ssh 自己解私钥时的那一句（见 [`reply`]）。
fn asks_for(kind: PromptKind, prompt: &str) -> bool {
    prompt_kind(prompt) == kind
        && (kind != PromptKind::Passphrase
            || prompt.trim_start().starts_with("Enter passphrase for key"))
}

/// 一次提问怎么答。
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// 用存着的回答
    Saved(String),
    /// 存着的是引用：向密钥来源取（`ask`：问不问得到人）。取到了 [`answered`]，没取到 [`declined`]
    Fetch {
        from: SecretRef,
        asked: Asked,
        ask: bool,
    },
    /// 问发起的客户端
    Ask(Asked),
    /// 不答（ssh 的这次认证失败）
    Refuse,
}

/// 要问客户端的一次提问。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// 问哪个客户端：它的连接号
    pub conn: u64,
    /// 引起这次连接的请求的编号；不知道是 0
    pub request: u64,
    /// 登录哪台主机时问的；客户端自己的 git 问的、`~/.ssh/config` 里的跳板机问的是空的
    pub host: String,
    /// 是 `~/.ssh/config` 里的跳板机问的：`用户@主机`
    pub jump: String,
    /// 这一种（密码、口令）已经答过一次：上次的不对
    pub retry: bool,
}

impl Asked {
    pub fn new(conn: u64, request: u64, host: &str, retry: bool) -> Asked {
        Asked {
            conn,
            request,
            host: host.to_string(),
            jump: String::new(),
            retry,
        }
    }
}

/// 登记一个连主机 `host` 的 ssh：返回要设到它的环境变量 `FR_ASKPASS_TAG` 上的标记。
/// `password_auth`：这台主机用密码登录（存着的是密码），不然存着的是私钥口令。
pub fn register(conn: u64, host: &str, secret: Option<String>, password_auth: bool) -> String {
    register_with(conn, host, secret, password_auth, true)
}

/// 同 [`register`]；`ask` 为假时存着的答不了就不答，不问客户端。
pub fn register_with(
    conn: u64,
    host: &str,
    secret: Option<String>,
    password_auth: bool,
    ask: bool,
) -> String {
    register_for((conn, 0), host, secret, password_auth, ask)
}

/// 同 [`register_with`]；`request` 是引起这次连接的请求的编号。
pub fn register_for(
    (conn, request): (u64, u64),
    host: &str,
    secret: Option<String>,
    password_auth: bool,
    ask: bool,
) -> String {
    let tag = format!("{PREFIX}{}", fr_core::askpass::random_token());
    let entry = Entry {
        conn,
        request,
        host: host.to_string(),
        secret,
        kind: match password_auth {
            true => PromptKind::Password,
            false => PromptKind::Passphrase,
        },
        used: 0,
        ask,
        typed: None,
        asked: Vec::new(),
        stopped: Arc::default(),
        direct: None,
    };
    ENTRIES.locked().insert(tag.clone(), entry);
    tag
}

/// 带着标记 `tag` 的 ssh 自己照 `~/.ssh/config` 去连 `destination`（没给它 `ProxyCommand`；`key` 是给它
/// 指定的私钥文件）：配置里可能写着跳板机，那台问的话也会带着这个标记。
pub fn direct(tag: &str, destination: &str, key: Option<&str>) {
    if let Some(entry) = ENTRIES.locked().get_mut(tag) {
        entry.direct = Some(Arc::new(Direct {
            destination: destination.to_string(),
            key: key.map(str::to_string),
            own: OnceLock::new(),
        }));
    }
}

/// 带着标记 `tag` 的 ssh 问的 `prompt` 是谁问的，`~/.ssh/config` 里给它配了跳板机没有（没配的总是它
/// 自己）。第一次要起 `ssh -G`，不能拿着 [`ENTRIES`] 的锁。
fn asker(tag: &str, prompt: &str) -> (Who, bool) {
    let direct = (ENTRIES.locked().get(tag)).and_then(|entry| entry.direct.clone());
    let own = (direct.as_ref()).and_then(|direct| {
        let to = (direct.destination.as_str(), direct.key.as_deref());
        (direct.own.get_or_init(|| Own::read(to, &config_of))).as_ref()
    });
    match own {
        Some(own) => (own.who(prompt), true),
        None => (Who::Own, false),
    }
}

/// 客户端回答了带着标记 `tag` 的 ssh 问的 `prompt`：问的正是这台主机登录要的那一种，先记在标记上。
pub fn answered(tag: &str, prompt: &str, answer: &str) {
    let (who, _) = asker(tag, prompt);
    let mut entries = ENTRIES.locked();
    if let Some(entry) = entries.get_mut(tag)
        && who == Who::Own
        && asks_for(entry.kind, prompt)
    {
        entry.typed = Some(answer.to_string());
    }
}

/// 带着标记 `tag` 的 ssh 撤掉了没有。
pub fn stopper(tag: &str) -> Arc<AtomicBool> {
    match ENTRIES.locked().get(tag) {
        Some(entry) => entry.stopped.clone(),
        None => Arc::new(AtomicBool::new(true)),
    }
}

/// 客户端没答（取消了、走了）、向密钥来源没取到带着标记 `tag` 的 ssh 问的：它再问什么都不再问客户端。OpenSSH 先键盘交互
/// 再密码，取消了头一种，换第二种还会再问一遍。
pub fn declined(tag: &str) {
    if let Some(entry) = ENTRIES.locked().get_mut(tag) {
        entry.ask = false;
    }
}

/// 带着这些标记的 ssh 登录上了：客户端答的记下（[`TYPED`]）。没答、自动回答的也记：随请求带来的
/// 可能是表单里填了却没存进钥匙圈的，之后开「文件」、转发时客户端拿不出来。
pub fn confirm(tags: &[String]) {
    let mut entries = ENTRIES.locked();
    let mut typed = TYPED.locked();
    for tag in tags {
        let Some(entry) = entries.get_mut(tag) else {
            continue;
        };
        let used = (entry.secret.clone()).filter(|secret| entry.used > 0 && !is_ref(secret));
        if let Some(answer) = entry.typed.take().or(used) {
            typed.insert((entry.conn, entry.host.clone()), answer);
        }
    }
}

/// 带着这些标记的 ssh 没登录上：自动回答的要是客户端输入过的那个，就不留了，下次再问。
pub fn reject(tags: &[String]) {
    let entries = ENTRIES.locked();
    let mut typed = TYPED.locked();
    for tag in tags {
        let Some(entry) = entries.get(tag) else {
            continue;
        };
        let key = (entry.conn, entry.host.clone());
        if entry.used > 0 && entry.secret.is_some() && typed.get(&key) == entry.secret.as_ref() {
            typed.remove(&key);
        }
    }
}

/// 带着这些标记的 ssh 登录上了：各台主机这次客户端答的密码、口令，交给调用的一方自己记（名单里的
/// 主机按主机记，不按客户端，见 [`crate::dial`]）。
pub fn learned(tags: &[String]) -> Vec<(String, String)> {
    let mut entries = ENTRIES.locked();
    (tags.iter())
        .filter_map(|tag| {
            let entry = entries.get_mut(tag)?;
            Some((entry.host.clone(), entry.typed.take()?))
        })
        .collect()
}

/// 带着这些标记的 ssh 里，自动回答过存着的密码、口令的是哪几台主机（没登录上时拿来判断是不是它错了）。
pub fn used(tags: &[String]) -> Vec<String> {
    let entries = ENTRIES.locked();
    (tags.iter())
        .filter_map(|tag| entries.get(tag))
        .filter(|entry| entry.used > 0 && entry.secret.is_some())
        .map(|entry| entry.host.clone())
        .collect()
}

/// 客户端断开了：它输入过的不留。
pub fn drop_conn(conn: u64) {
    TYPED.locked().retain(|(owner, _), _| *owner != conn);
}

/// 这几台主机删了、登录变了（地址、用户名、私钥）、存着的清除了：各个客户端输入过的都不留，
/// 不交给改过的主机。
pub fn forget_hosts(hosts: &[String]) {
    TYPED.locked().retain(|(_, host), _| !hosts.contains(host));
}

pub fn forget(tag: &str) {
    ENTRIES.locked().remove(tag);
    KEYGEN.locked().remove(tag);
}

/// 带着标记 `tag` 的 ssh 问了 `prompt`。不是这里登记的标记是 None。
///
/// 私钥口令只答 ssh 自己解私钥时的那一句（`Enter passphrase for key '…'`）：带着存着的口令的 ssh
/// 只用公钥认证（见 [`super::plan`]），服务器没法在键盘交互认证里问一句像这样的话骗走它。
pub fn reply(tag: &str, prompt: &str) -> Option<Reply> {
    if !tag.starts_with(PREFIX) {
        return None;
    }
    if let Some(passphrase) = KEYGEN.locked().get(tag) {
        return Some(match asks_new_passphrase(prompt) {
            true => Reply::Saved(passphrase.clone()),
            false => Reply::Refuse,
        });
    }
    let (who, jumps) = asker(tag, prompt);
    let mut entries = ENTRIES.locked();
    let entry = entries.get_mut(tag)?;
    let fits = who == Who::Own && asks_for(entry.kind, prompt);
    // 配置里的跳板机和它用同一把私钥时各解一遍：没存的，人答过的那个接着用
    let twice = jumps && entry.kind == PromptKind::Passphrase;
    let (secret, left) = match (&entry.secret, &entry.typed) {
        (Some(secret), _) => (Some(secret), entry.used < if twice { 2 } else { 1 }),
        (None, Some(typed)) => (Some(typed), twice && entry.used < 1),
        (None, None) => (None, false),
    };
    match (fits && left, secret.cloned()) {
        (true, Some(secret)) => {
            entry.used += 1;
            Some(match SecretRef::read(&secret) {
                Some(from) => Reply::Fetch {
                    from,
                    asked: Asked::new(entry.conn, entry.request, &entry.host, false),
                    ask: entry.ask,
                },
                None => Reply::Saved(secret),
            })
        }
        _ if entry.ask => {
            // 这一种自动答过、或者问过客户端了，ssh 还问：上次的不对。换一种认证方式时提示的写法会变
            // （先 `(u@h) Password:` 再 `u@h's password:`），按种类认。主机密钥、验证码不算
            let kind = prompt_kind(prompt);
            let (own, seen) = (who == Who::Own, (kind, who));
            let asked = entry.asked.contains(&seen);
            let retry = match (kind, &seen.1) {
                // 看不出是谁的：可能跳板机问过一遍，这台再问一遍
                (PromptKind::Other, _) | (_, Who::Unknown) => false,
                _ => asked || (own && entry.used > 0 && entry.kind == kind),
            };
            if kind != PromptKind::Other && !asked {
                entry.asked.push(seen.clone());
            }
            let host = if own { entry.host.as_str() } else { "" };
            Some(Reply::Ask(Asked {
                jump: match seen.1 {
                    Who::Jump(name) => name,
                    _ => String::new(),
                },
                ..Asked::new(entry.conn, entry.request, host, retry)
            }))
        }
        _ => Some(Reply::Refuse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 生成密钥时只答新口令的两问() {
        let tag = register_keygen("secret-1");
        let saved = Some(Reply::Saved("secret-1".into()));
        // 旧版、新版 ssh-keygen 的问法，第二遍
        assert_eq!(
            reply(&tag, "Enter passphrase (empty for no passphrase): "),
            saved
        );
        let newer = "Enter passphrase for \"/home/u/.ssh/k\" (empty for no passphrase): ";
        assert_eq!(reply(&tag, newer), saved);
        assert_eq!(reply(&tag, "Enter same passphrase again: "), saved);
        // 别的提问（登录密码、解别的私钥）不答
        assert_eq!(reply(&tag, "u@h's password: "), Some(Reply::Refuse));
        assert_eq!(
            reply(&tag, "Enter passphrase for key '/home/u/.ssh/id': "),
            Some(Reply::Refuse)
        );
        // 撤掉以后不认
        forget(&tag);
        assert_eq!(reply(&tag, "Enter same passphrase again: "), None);
    }

    #[test]
    fn 存着的只答问对的那一种_只答一次() {
        let tag = register(4, "h1", Some("pp".into()), false);
        let key = "Enter passphrase for key '/home/u/.ssh/id': ";
        let host_key = "… (yes/no/[fingerprint])? ";
        let asks = |conn: u64, retry: bool| Some(Reply::Ask(Asked::new(conn, 0, "h1", retry)));
        // 问的是密码、主机密钥：交给客户端（带着是哪台主机），存着的口令不算用掉
        assert_eq!(reply(&tag, "u@h's password: "), asks(4, false));
        assert_eq!(reply(&tag, host_key), asks(4, false));
        // 服务器在键盘交互认证里问的（前面带着「(用户@主机)」）：不答
        assert_eq!(
            reply(&tag, "(u@h) Enter passphrase for key 'k': "),
            asks(4, false)
        );
        assert_eq!(reply(&tag, key), Some(Reply::Saved("pp".into())));
        // 存着的答过了还问：上次的不对
        assert_eq!(reply(&tag, key), asks(4, true));
        // 没存：问客户端。同一种再问是上次答错了（提示换了写法也算）；主机密钥问几次都不算
        let empty = register(5, "h1", None, true);
        assert_eq!(reply(&empty, host_key), asks(5, false));
        assert_eq!(reply(&empty, "(u@h) Password: "), asks(5, false));
        assert_eq!(reply(&empty, "u@h's password: "), asks(5, true));
        assert_eq!(reply(&empty, host_key), asks(5, false));
        forget(&empty);
        // 客户端取消了：这个 ssh 换一种认证方式再问，也不再问客户端
        let declining = register(8, "h1", None, true);
        assert_eq!(reply(&declining, "(u@h) Password: "), asks(8, false));
        declined(&declining);
        assert_eq!(reply(&declining, "u@h's password: "), Some(Reply::Refuse));
        forget(&declining);
        // 不是这里的标记、撤掉了的
        assert_eq!(reply("c4", key), None);
        forget(&tag);
        assert_eq!(reply(&tag, key), None);
        // 不许问人的：存着的照答一次，别的不答
        let silent = register_with(6, "h1", Some("pw".into()), true, false);
        assert_eq!(
            reply(&silent, "… (yes/no/[fingerprint])? "),
            Some(Reply::Refuse)
        );
        assert_eq!(
            reply(&silent, "u@h's password: "),
            Some(Reply::Saved("pw".into()))
        );
        assert_eq!(reply(&silent, "u@h's password: "), Some(Reply::Refuse));
    }

    /// `~/.ssh/config` 里 `web` 经 `bastion` 连，`bastion` 再经 `outer`；`vm` 和它的跳板机同名。
    fn sample_config(destination: &str) -> Option<String> {
        let keys = "identityfile ~/.ssh/id_ed25519\nidentityfile ~/.ssh/id_rsa";
        Some(match destination {
            "web" => format!("user dba\nhostname 10.0.0.8\nport 22\n{keys}\nproxyjump bastion"),
            "bastion" => format!("user ops\nhostname bastion.example\n{keys}\nproxyjump outer"),
            "outer" => format!("user dba\nhostname outer.example\n{keys}\nproxyjump none"),
            "named" => {
                format!("user dba\nhostname 10.0.0.9\nhostkeyalias db\nproxycommand x\n{keys}")
            }
            "vm" => format!("user root\nhostname localhost\nport 2202\n{keys}\nproxyjump vm0:2201"),
            "vm0" => format!("user root\nhostname LOCALHOST\n{keys}\nproxyjump bastion"),
            _ => format!("user dba\nhostname {destination}\n{keys}"),
        })
    }

    fn own(destination: &str, key: Option<&str>) -> Option<Own> {
        Own::read((destination, key), &sample_config)
    }

    #[test]
    fn 看提示认出是谁问的() {
        assert_eq!(own("plain.example", None), None);
        let web = own("web", None).unwrap();
        assert!(!web.alike);
        for (prompt, who) in [
            ("dba@10.0.0.8's password: ", Who::Own),
            ("(dba@10.0.0.8) Password: ", Who::Own),
            ("(dba@10.0.0.8) Verification code: ", Who::Own),
            (
                "ops@bastion.example's password: ",
                Who::Jump("ops@bastion.example".into()),
            ),
            (
                "(ops@bastion.example) dba@10.0.0.8's password: ",
                Who::Jump("ops@bastion.example".into()),
            ),
            // 只差用户名、只差主机名，都不是它
            (
                "ops@10.0.0.8's password: ",
                Who::Jump("ops@10.0.0.8".into()),
            ),
            // 旧版 ssh 转述服务器的问话，不写是谁
            ("Password: ", Who::Unknown),
            ("Enter passphrase for key '/home/u/.ssh/id_rsa': ", Who::Own),
            (
                r"Enter passphrase for key 'C:\\Users\\u/.ssh/id_ed25519': ",
                Who::Own,
            ),
            (
                "Enter passphrase for key '/home/u/.ssh/jump key': ",
                Who::Key("jump key".into()),
            ),
        ] {
            assert_eq!(web.who(prompt), who, "{prompt}");
        }
        // 指定了私钥的只认它
        let keyed = own("web", Some(r"C:\keys\work")).unwrap();
        let key = |name: &str| format!("Enter passphrase for key '/k/{name}': ");
        assert_eq!(keyed.who(&key("work")), Who::Own);
        assert_eq!(keyed.who(&key("id_rsa")), Who::Key("id_rsa".into()));
        // 设了 HostKeyAlias 的，提示里写的是它；主机密钥带端口的去掉
        let named = own("named", None).unwrap();
        assert_eq!(named.who("dba@db's password: "), Who::Own);
        let trust = |host: &str| {
            format!(
                "The authenticity of host '{host} (<no hostip for proxy command>)' can't be \
                 established.\nED25519 key fingerprint is SHA256:abc.\nAre you sure you want to \
                 continue connecting (yes/no/[fingerprint])? "
            )
        };
        assert_eq!(named.who(&trust("[db]:2222")), Who::Own);
        assert_eq!(named.who(&trust("bastion.example")), Who::Unknown);
        // 和跳板机同名：分不出是谁
        let vm = own("vm", None).unwrap();
        assert!(vm.alike);
        assert_eq!(vm.who("root@localhost's password: "), Who::Unknown);
    }

    /// 登记一个照配置去连 `destination` 的（配置见 [`sample_config`]）。
    fn dialing(tag: &str, destination: &str) {
        direct(tag, destination, None);
        let entries = ENTRIES.locked();
        let direct = entries[tag].direct.as_ref().unwrap();
        direct.own.set(own(destination, None)).unwrap();
    }

    #[test]
    fn 配置里的跳板机问的_不答目标的密码_照它的名字问人() {
        let (jump, target) = (
            "ops@bastion.example's password: ",
            "(dba@10.0.0.8) Password: ",
        );
        let tag = register(71, "jumped", Some("pw".into()), true);
        dialing(&tag, "web");
        let from_jump = |retry: bool| {
            Some(Reply::Ask(Asked {
                jump: "ops@bastion.example".into(),
                ..Asked::new(71, 0, "", retry)
            }))
        };
        assert_eq!(reply(&tag, jump), from_jump(false));
        // 人答的是跳板机的，不当成目标的记下
        answered(&tag, jump, "bastion-pw");
        confirm(std::slice::from_ref(&tag));
        assert_eq!(known(71, "jumped", None), None);
        // 换了写法再问：上次的不对
        assert_eq!(
            reply(&tag, "(ops@bastion.example) Password: "),
            from_jump(true)
        );
        // 看不出是谁的：不答，也不说上次不对
        for _ in 0..2 {
            assert_eq!(
                reply(&tag, "Password: "),
                Some(Reply::Ask(Asked::new(71, 0, "", false)))
            );
        }
        // 轮到目标自己问：存着的还在
        assert_eq!(reply(&tag, target), Some(Reply::Saved("pw".into())));
        assert_eq!(
            reply(&tag, target),
            Some(Reply::Ask(Asked::new(71, 0, "jumped", true)))
        );
        forget(&tag);
        // 不许问人的：跳板机问的不答，目标问的照答
        let quiet = register_with(72, "jumped", Some("pw".into()), true, false);
        dialing(&quiet, "web");
        assert_eq!(reply(&quiet, jump), Some(Reply::Refuse));
        assert_eq!(reply(&quiet, target), Some(Reply::Saved("pw".into())));
        forget(&quiet);
        // 没存的：目标、跳板机各问各的，不互相算答错；答目标的才记下
        let empty = register(73, "jumped", None, true);
        dialing(&empty, "web");
        assert!(matches!(reply(&empty, jump), Some(Reply::Ask(asked)) if !asked.retry));
        answered(&empty, jump, "bastion-pw");
        assert_eq!(
            reply(&empty, target),
            Some(Reply::Ask(Asked::new(73, 0, "jumped", false)))
        );
        answered(&empty, target, "pw2");
        confirm(std::slice::from_ref(&empty));
        assert_eq!(known(73, "jumped", None), Some("pw2".to_string()));
        forget(&empty);
        drop_conn(73);
    }

    #[test]
    fn 配置里的跳板机用同一把私钥_口令各答一遍() {
        let key = |name: &str| format!("Enter passphrase for key '/home/u/.ssh/{name}': ");
        let tag = register(74, "keyed", Some("pp".into()), false);
        dialing(&tag, "web");
        let other = |retry: bool| Some(Reply::Ask(Asked::new(74, 0, "", retry)));
        assert_eq!(reply(&tag, &key("jump")), other(false));
        assert_eq!(reply(&tag, &key("jump")), other(true));
        for _ in 0..2 {
            assert_eq!(reply(&tag, &key("id_rsa")), Some(Reply::Saved("pp".into())));
        }
        assert_eq!(
            reply(&tag, &key("id_rsa")),
            Some(Reply::Ask(Asked::new(74, 0, "keyed", true)))
        );
        forget(&tag);
        // 没存的：人答过一遍，第二遍接着用，不说口令错误
        let typed = register(75, "keyed", None, false);
        dialing(&typed, "web");
        assert_eq!(
            reply(&typed, &key("id_rsa")),
            Some(Reply::Ask(Asked::new(75, 0, "keyed", false)))
        );
        answered(&typed, &key("id_rsa"), "pp");
        assert_eq!(
            reply(&typed, &key("id_rsa")),
            Some(Reply::Saved("pp".into()))
        );
        assert_eq!(
            reply(&typed, &key("id_rsa")),
            Some(Reply::Ask(Asked::new(75, 0, "keyed", true)))
        );
        forget(&typed);
    }

    #[test]
    fn 存的是引用_取一次_连着的期间不再取() {
        let (ask, host) = ("u@h's password: ", "ref-host");
        let from = SecretRef {
            from: "keepassxc/db".into(),
            name: "servers/web".into(),
        };
        let saved = || known(95, host, Some(from.text()));
        let first = register_with(95, host, saved(), true, false);
        let stopped = stopper(&first);
        let fetch = Reply::Fetch {
            from: from.clone(),
            asked: Asked::new(95, 0, host, false),
            ask: false,
        };
        assert_eq!(reply(&first, ask), Some(fetch));
        // 登录上了才留；引用本身不当密码留
        confirm(std::slice::from_ref(&first));
        assert_eq!(saved(), Some(from.text()));
        answered(&first, ask, "pw1");
        for _ in 0..2 {
            confirm(std::slice::from_ref(&first));
            assert_eq!(saved(), Some("pw1".to_string()));
        }
        assert!(!stopped.load(Ordering::Relaxed));
        forget(&first);
        assert!(stopped.load(Ordering::Relaxed) && stopper(&first).load(Ordering::Relaxed));
        // 用它没登录上（来源里改了密码）：下次再取
        let second = register(95, host, saved(), true);
        assert_eq!(reply(&second, ask), Some(Reply::Saved("pw1".into())));
        reject(std::slice::from_ref(&second));
        forget(&second);
        assert_eq!(saved(), Some(from.text()));
        // 没取到：不再问，也不再取
        let third = register(95, host, saved(), true);
        assert!(matches!(
            reply(&third, ask),
            Some(Reply::Fetch { ask: true, .. })
        ));
        declined(&third);
        assert_eq!(reply(&third, ask), Some(Reply::Refuse));
        forget(&third);
    }

    #[test]
    fn 输入过的密码_登录上了才留_用错了就不留_断开就清() {
        let (ask, host) = ("u@h's password: ", "typed-host");
        let known_now = |conn: u64| known(conn, host, None);
        // 客户端答了，还没登录上：不留
        let first = register(91, host, None, true);
        assert_eq!(
            reply(&first, ask),
            Some(Reply::Ask(Asked::new(91, 0, host, false)))
        );
        // 答的不是登录要的那一种（主机密钥、验证码）：不记
        answered(&first, "… (yes/no/[fingerprint])? ", "yes");
        confirm(std::slice::from_ref(&first));
        assert_eq!(known_now(91), None);
        answered(&first, ask, "pw1");
        assert_eq!(known_now(91), None);
        // 登录上了：这个客户端再连这台主机时自动回答；别的客户端、别的主机没有
        confirm(std::slice::from_ref(&first));
        forget(&first);
        assert_eq!(known_now(91), Some("pw1".to_string()));
        assert_eq!(known_now(92), None);
        assert_eq!(known(91, "other-host", None), None);
        // 存着的优先
        assert_eq!(
            known(91, host, Some("saved".into())),
            Some("saved".to_string())
        );
        let second = register(91, host, known_now(91), true);
        assert_eq!(reply(&second, ask), Some(Reply::Saved("pw1".into())));
        // 用它没登录上（主机上改了密码）：不留，下次再问
        reject(std::slice::from_ref(&second));
        forget(&second);
        assert_eq!(known_now(91), None);
        // 没用上就失败的（连不上、主机密钥没确认）不算它的错
        let third = register(91, host, None, true);
        answered(&third, ask, "pw2");
        confirm(std::slice::from_ref(&third));
        forget(&third);
        let fourth = register(91, host, known_now(91), true);
        reject(std::slice::from_ref(&fourth));
        forget(&fourth);
        assert_eq!(known_now(91), Some("pw2".to_string()));
        // 客户端断开：清掉
        drop_conn(91);
        assert_eq!(known_now(91), None);
        // 随请求带来的（没存进钥匙圈）用上并登录上了：也记下；没用上的不记
        let carried = register(93, host, Some("pw3".into()), true);
        confirm(std::slice::from_ref(&carried));
        assert_eq!(known(93, host, None), None);
        assert_eq!(reply(&carried, ask), Some(Reply::Saved("pw3".into())));
        confirm(std::slice::from_ref(&carried));
        forget(&carried);
        assert_eq!(known(93, host, None), Some("pw3".to_string()));
        drop_conn(93);
    }
}
