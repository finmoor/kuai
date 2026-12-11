//! SSH 会话的 ssh 要密码、口令、确认主机密钥时怎么答。
//!
//! 每个 ssh（目标主机的、各台跳板机的）各有一个 askpass 的标记，登记在这里：存着的密码或口令自动
//! 回答一次（问的正是存的那一种才答），别的提问（主机密钥、答错了再问、验证码）交给发起的客户端。
//! 连名单里的主机（[`crate::dial`]）、替别的电脑转接（[`crate::relay`]）的 ssh 也在这里登记。
//!
//! 没保存密码的主机：客户端输入过（弹框里答的、随请求带来的）、登录上了的那个留在内存里（[`TYPED`]），
//! 它连着的期间再连这台主机（再开终端、开「文件」）不再问。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use fr_core::askpass::{PromptKind, prompt_kind};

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
    used: bool,
    /// 存着的答不了时问不问客户端（客户端在后台自己重连时不问，直接失败）
    ask: bool,
    /// 客户端这次答的密码、口令：登录上了才记下（见 [`confirm`]）
    typed: Option<String>,
    /// 已经问过客户端哪几种（密码、口令）：同一种再问就是上次答错了
    asked: Vec<PromptKind>,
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
    (KEYGEN.lock().unwrap()).insert(tag.clone(), passphrase.to_string());
    tag
}

/// ssh-keygen 问的是不是新口令（`Enter passphrase (empty for no passphrase):`，新版带路径；
/// 第二遍 `Enter same passphrase again:`）。
fn asks_new_passphrase(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    prompt.starts_with("Enter same passphrase again")
        || (prompt.starts_with("Enter passphrase") && prompt.contains("empty for no passphrase"))
}

/// 连 `host` 用的密码、口令：存着的（`saved`），没有就是这个客户端连着的期间输入过的。
pub fn known(conn: u64, host: &str, saved: Option<String>) -> Option<String> {
    saved.or_else(|| {
        let typed = TYPED.lock().unwrap();
        typed.get(&(conn, host.to_string())).cloned()
    })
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
    /// 登录哪台主机时问的；客户端自己的 git 问的是空的
    pub host: String,
    /// 这一种（密码、口令）已经答过一次：上次的不对
    pub retry: bool,
}

impl Asked {
    pub fn new(conn: u64, request: u64, host: &str, retry: bool) -> Asked {
        Asked {
            conn,
            request,
            host: host.to_string(),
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
        used: false,
        ask,
        typed: None,
        asked: Vec::new(),
    };
    ENTRIES.lock().unwrap().insert(tag.clone(), entry);
    tag
}

/// 客户端回答了带着标记 `tag` 的 ssh 问的 `prompt`：问的正是这台主机登录要的那一种，先记在标记上。
pub fn answered(tag: &str, prompt: &str, answer: &str) {
    let mut entries = ENTRIES.lock().unwrap();
    if let Some(entry) = entries.get_mut(tag)
        && asks_for(entry.kind, prompt)
    {
        entry.typed = Some(answer.to_string());
    }
}

/// 客户端没答（取消了、走了）带着标记 `tag` 的 ssh 问的：它再问什么都不再问客户端。OpenSSH 先键盘交互
/// 再密码，取消了头一种，换第二种还会再问一遍。
pub fn declined(tag: &str) {
    if let Some(entry) = ENTRIES.lock().unwrap().get_mut(tag) {
        entry.ask = false;
    }
}

/// 带着这些标记的 ssh 登录上了：客户端答的记下（[`TYPED`]）。没答、自动回答的也记：随请求带来的
/// 可能是表单里填了却没存进钥匙圈的，之后开「文件」、转发时客户端拿不出来。
pub fn confirm(tags: &[String]) {
    let mut entries = ENTRIES.lock().unwrap();
    let mut typed = TYPED.lock().unwrap();
    for tag in tags {
        let Some(entry) = entries.get_mut(tag) else {
            continue;
        };
        let used = entry.secret.clone().filter(|_| entry.used);
        if let Some(answer) = entry.typed.take().or(used) {
            typed.insert((entry.conn, entry.host.clone()), answer);
        }
    }
}

/// 带着这些标记的 ssh 没登录上：自动回答的要是客户端输入过的那个，就不留了，下次再问。
pub fn reject(tags: &[String]) {
    let entries = ENTRIES.lock().unwrap();
    let mut typed = TYPED.lock().unwrap();
    for tag in tags {
        let Some(entry) = entries.get(tag) else {
            continue;
        };
        let key = (entry.conn, entry.host.clone());
        if entry.used && entry.secret.is_some() && typed.get(&key) == entry.secret.as_ref() {
            typed.remove(&key);
        }
    }
}

/// 带着这些标记的 ssh 登录上了：各台主机这次客户端答的密码、口令，交给调用的一方自己记（名单里的
/// 主机按主机记，不按客户端，见 [`crate::dial`]）。
pub fn learned(tags: &[String]) -> Vec<(String, String)> {
    let mut entries = ENTRIES.lock().unwrap();
    (tags.iter())
        .filter_map(|tag| {
            let entry = entries.get_mut(tag)?;
            Some((entry.host.clone(), entry.typed.take()?))
        })
        .collect()
}

/// 带着这些标记的 ssh 里，自动回答过存着的密码、口令的是哪几台主机（没登录上时拿来判断是不是它错了）。
pub fn used(tags: &[String]) -> Vec<String> {
    let entries = ENTRIES.lock().unwrap();
    (tags.iter())
        .filter_map(|tag| entries.get(tag))
        .filter(|entry| entry.used && entry.secret.is_some())
        .map(|entry| entry.host.clone())
        .collect()
}

/// 客户端断开了：它输入过的不留。
pub fn drop_conn(conn: u64) {
    TYPED.lock().unwrap().retain(|(owner, _), _| *owner != conn);
}

/// 这几台主机删了、登录变了（地址、用户名、私钥）、存着的清除了：各个客户端输入过的都不留，
/// 不交给改过的主机。
pub fn forget_hosts(hosts: &[String]) {
    TYPED
        .lock()
        .unwrap()
        .retain(|(_, host), _| !hosts.contains(host));
}

pub fn forget(tag: &str) {
    ENTRIES.lock().unwrap().remove(tag);
    KEYGEN.lock().unwrap().remove(tag);
}

/// 带着标记 `tag` 的 ssh 问了 `prompt`。不是这里登记的标记是 None。
///
/// 私钥口令只答 ssh 自己解私钥时的那一句（`Enter passphrase for key '…'`）：带着存着的口令的 ssh
/// 只用公钥认证（见 [`super::plan`]），服务器没法在键盘交互认证里问一句像这样的话骗走它。
pub fn reply(tag: &str, prompt: &str) -> Option<Reply> {
    if !tag.starts_with(PREFIX) {
        return None;
    }
    if let Some(passphrase) = KEYGEN.lock().unwrap().get(tag) {
        return Some(match asks_new_passphrase(prompt) {
            true => Reply::Saved(passphrase.clone()),
            false => Reply::Refuse,
        });
    }
    let mut entries = ENTRIES.lock().unwrap();
    let entry = entries.get_mut(tag)?;
    let fits = !entry.used && asks_for(entry.kind, prompt);
    match (fits, entry.secret.clone()) {
        (true, Some(secret)) => {
            entry.used = true;
            Some(Reply::Saved(secret))
        }
        _ if entry.ask => {
            // 这一种自动答过、或者问过客户端了，ssh 还问：上次的不对。换一种认证方式时提示的写法会变
            // （先 `(u@h) Password:` 再 `u@h's password:`），按种类认。主机密钥、验证码不算
            let kind = prompt_kind(prompt);
            let counted = kind != PromptKind::Other;
            let retry =
                counted && ((entry.used && entry.kind == kind) || entry.asked.contains(&kind));
            if counted && !entry.asked.contains(&kind) {
                entry.asked.push(kind);
            }
            Some(Reply::Ask(Asked::new(
                entry.conn,
                entry.request,
                &entry.host,
                retry,
            )))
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
