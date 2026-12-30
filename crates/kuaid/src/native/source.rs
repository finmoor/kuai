//! 另装的插件从哪来：主机上的目录，或 git 地址。
//!
//! 地址里的登录（`https://用户:令牌@…`）拆出来另存（[`super::safe`]），给 git 时经环境变量：不写进
//! `plugins.json`、命令行，也不给各端看。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use fr_core::exec::{Bounds, Ended};
use fr_core::i18n::tr;
use fr_core::tf;

use super::{installed, tree};

/// 取一份最多等多久
const CLONE: Duration = Duration::from_secs(300);
/// 问远端现在是哪个提交最多等多久
const ASK: Duration = Duration::from_secs(20);
/// 取到一半的放在插件的目录里，名字这样开头（以 `.` 开头的不当插件）
pub const STAGED: &str = ".staged-";

/// 取来放在一边的一份：没挪到位就丢了的，连目录一起删。
pub struct Staged {
    dir: PathBuf,
    /// git 取的是哪个提交
    pub commit: String,
    /// 从插件源取的
    pub library: Option<Taken>,
}

/// 从插件源取的是哪一份。
#[derive(Debug, Clone, Default)]
pub struct Taken {
    /// 在仓库里的哪个目录
    pub path: String,
    /// 那个目录在 git 里的编号
    pub tree: String,
}

impl Staged {
    /// 在 `plugins` 里占一个还没有的名字。
    pub fn new(plugins: &Path) -> Staged {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{STAGED}{}-{}",
            fr_core::store::now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        Staged {
            dir: plugins.join(name),
            commit: String::new(),
            library: None,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 挪到 `target`。
    pub fn settle(mut self, target: &Path) -> Result<(), String> {
        tree::rename(&self.dir, target).map_err(|err| err.to_string())?;
        self.dir = PathBuf::new();
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.dir.as_os_str().is_empty() {
            tree::remove(&self.dir);
        }
    }
}

pub fn is_git(source: &str) -> bool {
    ["http://", "https://", "ssh://", "git://", "git@"]
        .iter()
        .any(|prefix| source.starts_with(prefix))
}

/// 把 `https://用户:令牌@主机/…` 拆成不带登录的地址和登录（照地址里的写法），没有登录的后一半是空的。
/// ssh 的用户名不保密，留在地址里。
pub fn split_login(source: &str) -> (String, String) {
    let plain = || (source.to_string(), String::new());
    let Some((scheme, rest)) = source.split_once("://") else {
        return plain();
    };
    if !matches!(scheme, "http" | "https") {
        return plain();
    }
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    match host.rsplit_once('@') {
        Some((login, host)) => (format!("{scheme}://{host}{path}"), login.to_string()),
        None => plain(),
    }
}

/// 给 git 带上登录的环境变量。只写了用户名的，密码由凭据助手给。`beside`：测试的全局配置放在它旁边。
pub fn git_env(url: &str, login: &str, beside: &Path) -> Vec<(String, String)> {
    let mut env = login_env(url, login);
    // 凭据管理器把问过的主机记进全局配置：测试另给一份，不写进这台电脑的
    if cfg!(test) {
        let config = beside.with_extension("gitconfig");
        let config = config.to_string_lossy().into_owned();
        env.push(("GIT_CONFIG_GLOBAL".to_string(), config));
    }
    env
}

fn login_env(url: &str, login: &str) -> Vec<(String, String)> {
    use fr_core::term_link::percent_decode;
    let (key, value) = match login.split_once(':') {
        _ if login.is_empty() => return Vec::new(),
        Some((user, password)) => {
            let both = format!("{}:{}", percent_decode(user), percent_decode(password));
            let both = fr_core::b64::encode(both.as_bytes());
            let header = format!("Authorization: Basic {both}");
            (format!("http.{url}.extraHeader"), header)
        }
        None => (format!("credential.{url}.username"), percent_decode(login)),
    };
    [
        ("GIT_CONFIG_COUNT", "1".to_string()),
        ("GIT_CONFIG_KEY_0", key),
        ("GIT_CONFIG_VALUE_0", value),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .to_vec()
}

/// 记下的来源：目录写成完整的路径。
pub fn shown(source: &str) -> String {
    if is_git(source) {
        return source.to_string();
    }
    (std::fs::canonicalize(source).ok())
        .map(|path| crate::dirs::shown(&fr_core::dir::show(&path)))
        .unwrap_or_else(|| source.to_string())
}

/// 来源里现在的取一份来，放在 `plugins` 里的一边。目录先看是不是插件，免得写错了把一大片拷过来。
pub fn fetch(source: &str, login: &str, plugins: &Path) -> Result<Staged, String> {
    let mut staged = Staged::new(plugins);
    if is_git(source) {
        staged.commit = clone(source, "", login, plugins, staged.dir())?;
        return Ok(staged);
    }
    let from = Path::new(source);
    if !from.is_dir() {
        return Err(tf!("找不到目录 {path}", path = source));
    }
    installed::runnable(from)?;
    let whole = |path: &Path| std::fs::canonicalize(path).map_err(|err| err.to_string());
    if whole(plugins)?.starts_with(whole(from)?) {
        return Err(tr("该目录包含 Kuai 存放插件的目录，无法安装").to_string());
    }
    tree::copy(from, staged.dir())?;
    Ok(staged)
}

/// 带上 `url` 的登录 `login`，运行一条 git。
fn git(
    url: &str,
    login: &str,
    plugins: &Path,
    limit: Duration,
    args: &[&str],
) -> Result<(Vec<u8>, fr_core::exec::Finished), String> {
    fr_core::exec::unattended(plugins, args, limit, &git_env(url, login, plugins))
        .map_err(|err| format!("{err:#}"))?
        .ok_or_else(late)
}

pub fn late() -> String {
    tr("git 未在时限内完成").to_string()
}

/// 取 `url` 的分支、标签 `branch`（空着是默认的），放在 `beside` 里的一边。
pub fn fetch_at(url: &str, branch: &str, login: &str, beside: &Path) -> Result<Staged, String> {
    let mut staged = Staged::new(beside);
    staged.commit = clone(url, branch, login, beside, staged.dir())?;
    Ok(staged)
}

/// `git clone --depth 1`，取完去掉 `.git`（目录里的每个文件都算进摘要）。回取下来的提交。
fn clone(
    url: &str,
    branch: &str,
    login: &str,
    plugins: &Path,
    into: &Path,
) -> Result<String, String> {
    let target = into.to_string_lossy();
    let picked = format!("--branch={branch}");
    let mut args = vec!["clone", "--quiet", "--depth", "1"];
    if !branch.is_empty() {
        args.push(&picked);
    }
    args.extend(["--", url, &target]);
    let big = || tree::over(into, tree::COPY_MAX);
    let bounds = Bounds {
        time: CLONE,
        output: usize::MAX,
        stop: Some(&big),
    };
    let env = git_env(url, login, plugins);
    let ended = fr_core::exec::unattended_with(plugins, &args, None, &env, bounds);
    let done = match ended.map_err(|err| format!("{err:#}"))? {
        Ended::Done(_, done) => done,
        Ended::Stopped => return Err(tree::too_big()),
        Ended::Late | Ended::Enough(_) => return Err(late()),
    };
    if done.code != Some(0) {
        let err = fr_core::git::explain(&done.stderr);
        return Err(tf!("git clone 失败：{err}", err));
    }
    let (head, _) = git(
        url,
        login,
        plugins,
        ASK,
        &["-C", &target, "rev-parse", "HEAD"],
    )?;
    tree::remove(&into.join(".git"));
    Ok(String::from_utf8_lossy(&head).trim().to_string())
}

/// 远端现在的提交（`git ls-remote <地址> HEAD`）。
pub fn remote_head(url: &str, login: &str, plugins: &Path) -> Result<String, String> {
    branch_head(url, "", login, plugins)
}

/// 同 [`remote_head`]，分支、标签 `branch` 的（空着是默认的）。
pub fn branch_head(
    url: &str,
    branch: &str,
    login: &str,
    plugins: &Path,
) -> Result<String, String> {
    let what = match branch {
        "" => "HEAD",
        branch => branch,
    };
    let (out, done) = git(url, login, plugins, ASK, &["ls-remote", "--", url, what])?;
    let text = String::from_utf8_lossy(&out);
    let head = text.split_whitespace().next().unwrap_or_default();
    match done.code == Some(0) && head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()) {
        true => Ok(head.to_string()),
        false => {
            let err = fr_core::git::explain(&done.stderr);
            Err(tf!("无法访问来源：{err}", err))
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn 地址里的登录拆得出来() {
        let split = |source: &str| {
            let (url, login) = split_login(source);
            format!("{url} {login}")
        };
        for (source, expected) in [
            (
                "https://me:to%40ken@example.com/a/b.git",
                "https://example.com/a/b.git me:to%40ken",
            ),
            (
                "http://me@example.com:8080/a",
                "http://example.com:8080/a me",
            ),
            // 后面路径里的 @ 不算；密码里没转义的 @ 算密码的
            ("https://example.com/a@b/c", "https://example.com/a@b/c "),
            (
                "https://me:a@b@example.com/c",
                "https://example.com/c me:a@b",
            ),
            ("https://:t@example.com", "https://example.com :t"),
            ("ssh://git@example.com/a", "ssh://git@example.com/a "),
            ("git@example.com:a/b.git", "git@example.com:a/b.git "),
            ("/home/me/x", "/home/me/x "),
        ] {
            assert_eq!(split(source), expected);
        }
    }

    /// 要登录的假服务：不带登录是 401，带了是 404（看得出 git 带没带、带的什么）。
    pub fn server() -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/a/b.git", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 8192];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).to_string();
                let login = (request.lines())
                    .find_map(|line| line.strip_prefix("Authorization: "))
                    .unwrap_or_default()
                    .to_string();
                let status = match login.is_empty() {
                    true => "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"",
                    false => "404 Not Found",
                };
                let _ = tx.send(login);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        (url, rx)
    }

    #[test]
    fn 登录经环境变量给git_报错里没有() {
        let (url, asked) = server();
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let Err(err) = fetch(&url, "me:to%40ken", &dir.0) else {
            panic!("取到了");
        };
        assert!(err.contains("未找到仓库") && !err.contains("ken"), "{err}");
        // 头一次就带着
        let header = asked.recv().unwrap();
        let sent = header.strip_prefix("Basic ").unwrap();
        assert_eq!(fr_core::b64::decode(sent).unwrap(), b"me:to@ken");
        // 没给登录的自己失败，不等人
        let late = tr("git 未在时限内完成");
        let Err(err) = fetch(&url, "", &dir.0) else {
            panic!("取到了");
        };
        assert!(!err.contains(late), "{err}");
        let err = remote_head(&url, "", &dir.0).unwrap_err();
        assert!(!err.contains(late), "{err}");
        // 没取成的不留下东西
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
        let _ = std::fs::remove_file(dir.0.with_extension("gitconfig"));
    }
}
