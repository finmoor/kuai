//! 这台主机的代理（写法和环境变量见 `fr_core::proxy`）：现在设的是哪个、就绪没有、等它就绪。
//!
//! - 设的值在状态文件里（`workspaces.json` 的 `proxy`、`opencode_standalone`）。起程序时现取：文件变了
//!   才重新解析（桌面端在常驻进程不可用时会直接改文件），顺带换掉 git 带的代理（`fr_core::git::set_proxy`）。
//! - 就绪：代理的端口连得上。结果存一小会儿（连上的 [`PROBE_KEPT`]，连不上的 [`PROBE_RETRY`]），几处
//!   同时在等时不各连各的；代理刚起来时不会因为存着的「连不上」多等。
//! - 等（[`wait_ready`]）：带命令的新建会话、对话会话、定时任务、用量重置后的自动继续在启动前调。
//!   没设、已就绪的马上返回；没就绪的每 [`POLL`] 看一次，期间设置改了照新的来，直到就绪、取消、超时。

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::proxy::{Proxy, State, Wait};

/// 后台的（定时任务、自动继续）最多等多久（见 [`background_limit`]）
const BACKGROUND_LIMIT: Duration = Duration::from_secs(600);
/// 多久看一次代理就绪没有
const POLL: Duration = Duration::from_secs(1);
/// 看取消的间隔（比 [`POLL`] 短，点了取消马上停）
const SLICE: Duration = Duration::from_millis(200);
/// 连本机的代理最多等多久（连不上的会马上被拒，等的是没有回应的）
const PROBE_LOCAL: Duration = Duration::from_millis(500);
/// 连别处的代理最多等多久
const PROBE_REMOTE: Duration = Duration::from_secs(2);
/// 连上了的结果存多久
const PROBE_KEPT: Duration = Duration::from_secs(1);
/// 连不上的结果存多久
const PROBE_RETRY: Duration = Duration::from_millis(200);

/// 用哪个状态文件；没设用默认的（`fr_core::store::path`）
static FILE: OnceLock<PathBuf> = OnceLock::new();
/// 状态文件里和代理有关的设置
#[derive(Clone, Default)]
struct Setting {
    proxy: Option<Proxy>,
    /// OpenCode 以 `--standalone` 启动（见 [`opencode_standalone`]）
    opencode_standalone: bool,
}
/// 读到的状态文件：修改时刻、大小和其中的设置
type Loaded = (Option<SystemTime>, u64, Setting);
/// 上次读到的
static CACHE: Mutex<Option<Loaded>> = Mutex::new(None);
/// 上次连代理的结果：哪个地址、什么时候、连上了没有
static PROBED: Mutex<Option<(String, Instant, bool)>> = Mutex::new(None);
/// 正在等代理的有几个
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// 后台的（定时任务、自动继续）最多等多久：10 分钟，测试时用环境变量 `FR_KUAID_PROXY_WAIT`
/// （毫秒）改短。
pub fn background_limit() -> Duration {
    static LIMIT: OnceLock<Duration> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("FR_KUAID_PROXY_WAIT")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map_or(BACKGROUND_LIMIT, Duration::from_millis)
    })
}

/// 后台的等到了头：「代理 … 在 10 分钟内未就绪」。
pub fn timed_out(proxy: &str) -> String {
    fr_core::tf!(
        "代理 {proxy} 在 {minutes} 分钟内未就绪",
        proxy,
        minutes = (background_limit().as_secs() / 60).to_string()
    )
}

/// 常驻进程启动时：用哪个状态文件，先读一次（git 带上代理）。
pub fn init(path: PathBuf) {
    let _ = FILE.set(path);
    refresh();
}

/// 状态改过了（`state.apply`）：下次取时重新读。
pub fn refresh() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    current();
}

/// 现在设的代理；没设、写法不对的是 None。
pub fn current() -> Option<Proxy> {
    setting().proxy
}

/// 设了代理，并且选了 OpenCode 以 `--standalone` 启动：kuaid 输入 OpenCode 的命令、列它的模型时
/// 加上（[`fr_core::task::opencode_standalone`]）。
pub fn opencode_standalone() -> bool {
    let setting = setting();
    setting.proxy.is_some() && setting.opencode_standalone
}

/// 状态文件里的设置：文件没变用上次读到的。
fn setting() -> Setting {
    let path = match FILE.get() {
        Some(path) => path.clone(),
        // 单元测试不读用户的状态文件
        None if cfg!(test) => return Setting::default(),
        None => fr_core::store::path(),
    };
    let meta = std::fs::metadata(&path).ok();
    let modified = meta.as_ref().and_then(|meta| meta.modified().ok());
    let len = meta.as_ref().map_or(0, |meta| meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, size, setting)) = cache.as_ref()
        && modified.is_some()
        && *at == modified
        && *size == len
    {
        return setting.clone();
    }
    let store = fr_core::store::load(&path);
    let setting = Setting {
        proxy: store.proxy(),
        opencode_standalone: store.opencode_standalone,
    };
    fr_core::git::set_proxy(setting.proxy.as_ref());
    *cache = Some((modified, len, setting.clone()));
    setting
}

/// 把现在设的代理加进要交给程序的环境变量（没设不动）。
pub fn add_env(env: &mut Vec<(String, String)>) {
    if let Some(proxy) = current() {
        fr_core::proxy::apply(env, &proxy, cfg!(windows));
    }
}

/// 开 shell 时带的代理是 `opened`，现在是 [`current`]：不一样时（等的时候改了、清了）在要输入的命令
/// 前面加一句改这个 shell 的环境（`shell` 的写法），没改是空的。
pub fn env_prefix(opened: Option<&Proxy>, shell: fr_core::task::Shell) -> String {
    use fr_core::task::Shell;
    let now = current();
    if now.as_ref() == opened {
        return String::new();
    }
    let vars = |proxy: Option<&Proxy>| {
        let mut env = Vec::new();
        if let Some(proxy) = proxy {
            fr_core::proxy::apply(&mut env, proxy, cfg!(windows));
        }
        env
    };
    let set = vars(now.as_ref());
    let unset: Vec<String> = (vars(opened).into_iter())
        .map(|(key, _)| key)
        .filter(|key| !set.iter().any(|(name, _)| name == key))
        .collect();
    let (mut parts, join): (Vec<String>, &str) = match shell {
        Shell::Posix => (
            (set.iter())
                .map(|(key, value)| format!("export {key}='{}'", value.replace('\'', r"'\''")))
                .chain(unset.iter().map(|key| format!("unset {key}")))
                .collect(),
            "; ",
        ),
        Shell::PowerShell => (
            (set.iter())
                .map(|(key, value)| format!("$env:{key}='{}'", value.replace('\'', "''")))
                .chain(unset.iter().map(|key| format!("$env:{key}=$null")))
                .collect(),
            "; ",
        ),
        Shell::Cmd => (
            (set.iter())
                .map(|(key, value)| format!("set \"{key}={value}\""))
                .chain(unset.iter().map(|key| format!("set \"{key}=\"")))
                .collect(),
            " & ",
        ),
    };
    if parts.is_empty() {
        return String::new();
    }
    parts.push(String::new());
    parts.join(join)
}

/// kuaid 替用户输入的命令按代理的设置改：OpenCode 以 `--standalone` 启动（[`opencode_standalone`]）。
pub fn adjust(launch: &fr_core::task::Launch) -> fr_core::task::Launch {
    let mut launch = launch.clone();
    if opencode_standalone() {
        launch.command = fr_core::task::opencode_standalone(&launch.command);
    }
    launch
}

/// 代理的端口连得上。
pub fn ready(proxy: &Proxy) -> bool {
    let addr = proxy.addr();
    if let Some((probed, at, ok)) = PROBED.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *probed == addr
        && at.elapsed() < if *ok { PROBE_KEPT } else { PROBE_RETRY }
    {
        return *ok;
    }
    let ok = probe(proxy);
    *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = Some((addr, Instant::now(), ok));
    ok
}

fn probe(proxy: &Proxy) -> bool {
    let local = matches!(proxy.host.as_str(), "localhost" | "127.0.0.1" | "::1");
    let wait = if local { PROBE_LOCAL } else { PROBE_REMOTE };
    let Ok(addrs) = (proxy.host.as_str(), proxy.port).to_socket_addrs() else {
        return false;
    };
    addrs
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, wait).is_ok())
}

/// 设了代理、还没就绪：它的地址（`主机:端口`）。没设、已就绪的是 None。
pub fn blocked() -> Option<String> {
    let proxy = current()?;
    (!ready(&proxy)).then(|| proxy.addr())
}

/// 常驻进程页要的：设了代理时就绪没有、有几个在等。
pub fn state() -> Option<State> {
    let proxy = current()?;
    Some(State {
        ready: ready(&proxy),
        // 密码不往外报（常驻进程页、`kuai status --json`）
        url: proxy.shown(),
        waiting: WAITING.load(Ordering::SeqCst),
    })
}

/// 等的结果。
#[derive(Debug, PartialEq, Eq)]
pub enum Waited {
    /// 就绪了（或者没设代理、设置改成了不设）
    Ready,
    /// 取消了
    Cancelled,
    /// 超时了：等的是哪个代理（`主机:端口`）
    TimedOut(String),
}

/// 在等的计数（[`state`] 的 `waiting`），离开时减掉。
struct Counted;

impl Drop for Counted {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 设了代理、还没就绪时等它就绪。`run`：就绪后运行什么（界面上写，见 [`Wait::run`]）；`limit`：
/// 最多等多久，None 是一直等；`cancelled`：返回真就不等了；`on_wait`：开始等、换了代理时给要显示的
/// [`Wait`]，等完（无论结果）给 None。不用等的不调 `on_wait`。
pub fn wait_ready(
    run: &str,
    limit: Option<Duration>,
    mut cancelled: impl FnMut() -> bool,
    mut on_wait: impl FnMut(Option<Wait>),
) -> Waited {
    let started = Instant::now();
    let mut shown: Option<Wait> = None;
    let mut counted: Option<Counted> = None;
    let waited = loop {
        let Some(proxy) = current() else {
            break Waited::Ready;
        };
        if ready(&proxy) {
            break Waited::Ready;
        }
        let addr = proxy.addr();
        if shown.as_ref().is_none_or(|wait| wait.proxy != addr) {
            let wait = Wait {
                proxy: addr.clone(),
                since: shown.as_ref().map_or_else(now_ms, |wait| wait.since),
                run: run.to_string(),
            };
            if counted.is_none() {
                WAITING.fetch_add(1, Ordering::SeqCst);
                counted = Some(Counted);
            }
            on_wait(Some(wait.clone()));
            shown = Some(wait);
        }
        if limit.is_some_and(|limit| started.elapsed() >= limit) {
            break Waited::TimedOut(addr);
        }
        let slept = Instant::now();
        let mut stop = false;
        while slept.elapsed() < POLL {
            if cancelled() {
                stop = true;
                break;
            }
            std::thread::sleep(SLICE);
        }
        if stop {
            break Waited::Cancelled;
        }
    };
    if shown.is_some() {
        on_wait(None);
    }
    drop(counted);
    waited
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |at| at.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn 端口连得上才算就绪() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let up = Proxy::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        assert!(probe(&up));
        drop(listener);
        assert!(!probe(&up));
    }
    #[test]
    fn 等的时候清了代理_输入前先清掉_shell_里开的时候那份() {
        use fr_core::task::Shell;
        // 单元测试里没设代理（不读状态文件）
        assert_eq!(env_prefix(None, Shell::Posix), "");
        let old = Proxy::parse("http://127.0.0.1:7890").unwrap();
        let posix = env_prefix(Some(&old), Shell::Posix);
        assert!(posix.contains("unset HTTP_PROXY") && posix.ends_with("; "));
        let ps = env_prefix(Some(&old), Shell::PowerShell);
        assert!(ps.contains("$env:HTTPS_PROXY=$null") && ps.ends_with("; "));
        let cmd = env_prefix(Some(&old), Shell::Cmd);
        assert!(cmd.contains(r#"set "HTTP_PROXY=""#) && cmd.ends_with(" & "));
    }
}
