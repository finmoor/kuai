//! kuaid 替远程页的 ssh 问的话（第一次连接时确认主机密钥、存的密码不对时再问）交给界面弹框，等用户
//! 答。问的线程（fr-channel 起的）一直等到答了、取消或者等太久。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use fr_core::askpass::{PromptKind as Asked, host_key_prompt, prompt_kind};

use crate::app::{Core, Listener};

/// 等用户答最多这么久：手机放下了没人答，ssh 那边也早超时了
const ANSWER_WAIT: Duration = Duration::from_secs(10 * 60);

/// 在等回答的提问：编号 → 交回答的地方
static WAITING: LazyLock<Mutex<HashMap<u64, mpsc::Sender<Option<String>>>>> =
    LazyLock::new(Mutex::default);
static NEXT: AtomicU64 = AtomicU64::new(0);
/// 没答（取消、等太久）的提问一共几个
static DECLINED: AtomicU64 = AtomicU64::new(0);

/// 没答的提问一共几个：前后两次不同，中间有弹框点了取消（添加主机时用）。
pub(crate) fn declined() -> u64 {
    DECLINED.load(Ordering::Relaxed)
}

/// 一个要用户答的提问。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PromptView {
    pub id: u64,
    pub kind: PromptKind,
    /// ssh 的原话（密码、口令、别的提问显示它：里面写着是哪个账户、哪台主机）
    pub prompt: String,
    /// 主机密钥：哪台主机（ssh 的写法）、密钥类型、指纹
    pub host: String,
    pub key_type: String,
    pub fingerprint: String,
    /// 同一种已经答过一次：上次的不对
    pub retry: bool,
    /// 连窗口的主机时替哪一台问的（名字，途中的跳板机也算）：ssh 在电脑上跑。「远程」页的是空的
    pub of: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PromptKind {
    /// 第一次连这台主机：信任它的密钥吗（答 `yes`）
    HostKey,
    Password,
    Passphrase,
    /// 别的（验证码这些）：照原话问，答的照原样给
    Text,
}

/// 程序启动时设一次：提问交给 `listener`。
pub(crate) fn install(listener: Arc<dyn Listener>) {
    let result = fr_channel::init_remote_prompts(move |prompt, host, retry| {
        let of = host.map(|host| host.name.clone()).unwrap_or_default();
        ask(listener.as_ref(), prompt, retry, of)
    });
    if let Err(err) = result {
        log::warn!("Could not set prompt callback: {err:#}");
    }
}

fn view(id: u64, prompt: &str, retry: bool) -> PromptView {
    let mut view = PromptView {
        id,
        kind: PromptKind::Text,
        prompt: prompt.trim().to_string(),
        host: String::new(),
        key_type: String::new(),
        fingerprint: String::new(),
        retry,
        of: String::new(),
    };
    if let Some(key) = host_key_prompt(prompt) {
        view.kind = PromptKind::HostKey;
        view.host = key.host;
        view.key_type = key.key_type;
        view.fingerprint = key.fingerprint;
        return view;
    }
    view.kind = match prompt_kind(prompt) {
        Asked::Password => PromptKind::Password,
        Asked::Passphrase => PromptKind::Passphrase,
        Asked::Other => PromptKind::Text,
    };
    view
}

/// 问用户，等回答；取消、等太久是 None。
fn ask(listener: &dyn Listener, prompt: &str, retry: bool, of: String) -> Option<String> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, rx) = mpsc::channel();
    WAITING.lock().unwrap().insert(id, tx);
    listener.prompt(PromptView {
        of,
        ..view(id, prompt, retry)
    });
    let answer = rx.recv_timeout(ANSWER_WAIT).ok().flatten();
    // 等太久的：弹框还开着，关掉
    if WAITING.lock().unwrap().remove(&id).is_some() {
        listener.prompt_closed(id);
    }
    if answer.is_none() {
        DECLINED.fetch_add(1, Ordering::Relaxed);
    }
    answer
}

#[uniffi::export]
impl Core {
    /// 答提问 `id`；`answer` 为空是取消。主机密钥答 `yes` 是信任。
    pub fn answer_prompt(&self, id: u64, answer: Option<String>) {
        if let Some(tx) = WAITING.lock().unwrap().remove(&id) {
            let _ = tx.send(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_key_and_password() {
        let prompt = "The authenticity of host '203.0.113.12 (203.0.113.12)' can't be established.\nED25519 key fingerprint is SHA256:abcDEF123.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let asked = view(1, prompt, false);
        assert_eq!(asked.kind, PromptKind::HostKey);
        assert_eq!(asked.fingerprint, "SHA256:abcDEF123");
        assert_eq!(asked.key_type, "ED25519");
        let asked = view(2, "deploy@203.0.113.12's password: ", true);
        assert_eq!(asked.kind, PromptKind::Password);
        assert!(asked.retry);
        assert_eq!(
            view(3, "Enter passphrase for key '/k': ", false).kind,
            PromptKind::Passphrase
        );
        assert_eq!(view(4, "Verification code: ", false).kind, PromptKind::Text);
    }
}
