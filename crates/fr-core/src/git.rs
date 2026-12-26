//! 执行 git 命令。

use crate::i18n::tr;
use crate::tf;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};

use anyhow::{Result, bail};

/// 每次调用 git 都带的配置：路径里的中文不转义、日志按 UTF-8 输出、不显示签名、不带颜色、列表一行一个。
const CONFIG: &[&str] = &[
    "-c",
    "core.quotepath=false",
    "-c",
    "i18n.logOutputEncoding=UTF-8",
    "-c",
    "log.showSignature=false",
    "-c",
    "color.ui=false",
    "-c",
    "column.ui=never",
];

/// 每个 git 进程额外带的环境变量：让 git 要密码时来问我们，见 [`crate::askpass`]。
static EXTRA_ENV: OnceLock<Vec<(String, String)>> = OnceLock::new();

/// 设置每个 git 进程额外带的环境变量。只有第一次调用起作用，程序启动时调用。
pub fn set_extra_env(env: Vec<(String, String)>) {
    let _ = EXTRA_ENV.set(env);
}

/// [`set_extra_env`] 设的环境变量；没设是空的。kuaid 起 ssh 时也带上（要密码时一样来问）。
pub fn extra_env() -> &'static [(String, String)] {
    EXTRA_ENV.get().map_or(&[], Vec::as_slice)
}

/// 每个 git 进程带的代理变量（这台主机设的代理，见 [`crate::proxy`]）：随设置变，和 [`EXTRA_ENV`]
/// 分开放。git 自己配了 `http.proxy` 的以它为准；SSH 的远程不受影响。
static PROXY_ENV: RwLock<Vec<(String, String)>> = RwLock::new(Vec::new());

/// 换掉 git 用的代理；`None` 是不设，照进程原有的环境。
pub fn set_proxy(proxy: Option<&crate::proxy::Proxy>) {
    let vars = match proxy {
        Some(proxy) => {
            let existing: Vec<String> = std::env::vars()
                .filter(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY"))
                .map(|(_, value)| value)
                .collect();
            let existing: Vec<&str> = existing.iter().map(String::as_str).collect();
            crate::proxy::vars(proxy, &existing, !cfg!(windows))
        }
        None => Vec::new(),
    };
    *PROXY_ENV.write().unwrap_or_else(|e| e.into_inner()) = vars;
}

/// 起 git 用的程序：平时按 PATH 找。Windows 上常驻进程启动以后才装的 git 不在它自己的 PATH 里，
/// kuaid 照注册表现在的 PATH 找到以后记在这里（[`set_program`]）。
static PROGRAM: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 以后起 git 都用这个程序（完整路径）。
pub fn set_program(path: PathBuf) {
    *PROGRAM.write().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

/// 起 git 用的程序：[`set_program`] 设过的，不然是 `git`（按 PATH 找）。
pub fn program() -> OsString {
    match &*PROGRAM.read().unwrap_or_else(|e| e.into_inner()) {
        Some(path) => path.clone().into_os_string(),
        None => "git".into(),
    }
}

/// `git --version` 里的版本号：`git version 2.34.1` → (2, 34, 1)；Windows 版的
/// `2.45.1.windows.1`、macOS 的 `2.39.3 (Apple Git-146)` 取前三段。认不出是 None。
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let version = text.trim().strip_prefix("git version ")?;
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .map(str::parse::<u32>);
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch))) => Some((major, minor, patch)),
        (Some(Ok(major)), Some(Ok(minor)), _) => Some((major, minor, 0)),
        _ => None,
    }
}

/// Kuai 要的最低 git 版本：提交详情用的 `show --diff-merges`（2.31）。用到的还有 `merge
/// --autostash`（2.27）、`stash push --pathspec-from-file`（2.26）。工作树清单的 `-z` 要 2.36，
/// 握手报的 git（`git --version` 的输出）在状态里怎么写：「git 2.45.1」，没有 git 是「未找到 git」。
pub fn label(raw: &str) -> String {
    match raw.trim() {
        "" => tr("未找到 git").to_string(),
        raw => format!("git {}", raw.trim_start_matches("git version ")),
    }
}

/// 主机上装（`old` 是升级）git 的命令，和它前面那一句（「Debian、Ubuntu 安装命令：」这类）。
/// Ubuntu 20.04 这类旧系统自带的低于要求，要从 git 官方的 PPA 装；Windows 用 winget。
pub fn install_command(windows: bool, old: bool) -> (&'static str, &'static str) {
    match (windows, old) {
        (false, false) => (
            tr("Debian、Ubuntu 安装命令："),
            "sudo apt update && sudo apt install -y git",
        ),
        (false, true) => (
            tr("Ubuntu 升级命令："),
            "sudo add-apt-repository -y ppa:git-core/ppa && sudo apt update && sudo apt install -y git",
        ),
        (true, false) => (
            tr("Windows 安装命令："),
            "winget install --id Git.Git -e --source winget",
        ),
        (true, true) => (
            tr("Windows 升级命令："),
            "winget upgrade --id Git.Git -e --source winget",
        ),
    }
}

/// 更老的按行读（Ubuntu 22.04 自带 2.34），见 [`crate::worktree::has_nul`]。
pub const MIN_VERSION: (u32, u32, u32) = (2, 31, 0);

/// 起 git 失败时的报错。找不到 git（新装的 Windows 上没有）时说清楚要装什么（[`Missing`]），别的照原样
/// 带上命令。
pub fn spawn_error<S: AsRef<str>>(err: std::io::Error, args: &[S]) -> anyhow::Error {
    if err.kind() == std::io::ErrorKind::NotFound {
        return anyhow::Error::new(Missing);
    }
    let join = args.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(" ");
    anyhow::Error::new(err).context(tf!("无法启动 git {join}", join))
}

/// 找不到 git，显示为 [`missing`]。和 git 自己报的错分开（[`is_missing`]）：别当成「不是仓库」。
#[derive(Debug)]
pub struct Missing;

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&missing())
    }
}

impl std::error::Error for Missing {}

/// `err` 是不是找不到 git（[`spawn_error`] 给的 [`Missing`]）。
pub fn is_missing(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| cause.is::<Missing>())
}

/// 找不到 git 时给人看的话。
pub fn missing() -> String {
    let (major, minor, _) = MIN_VERSION;
    let min = format!("{major}.{minor}");
    if cfg!(windows) {
        tf!(
            "未找到 git。请安装 Git for Windows {min} 或更高版本（git-scm.com），再重启 Kuai。",
            min
        )
    } else {
        tf!("未找到 git。请安装 git {min} 或更高版本。", min)
    }
}

/// git 比 [`MIN_VERSION`] 旧时返回它的版本号（`2.25.1`），给人看。认不出版本的（没装 git、输出
/// 认不得）不算旧：照常执行，出错时 git 自己会说。
pub fn too_old(version: Option<(u32, u32, u32)>) -> Option<String> {
    version
        .filter(|version| *version < MIN_VERSION)
        .map(|(major, minor, patch)| format!("{major}.{minor}.{patch}"))
}

/// 这台电脑上的 git 的版本号，只查一次。
pub fn local_version() -> Option<(u32, u32, u32)> {
    static VERSION: OnceLock<Option<(u32, u32, u32)>> = OnceLock::new();
    *VERSION.get_or_init(|| {
        let out = run(Path::new("."), &["--version"]).ok()?;
        parse_version(&String::from_utf8_lossy(&out))
    })
}

/// 按 sh 的规矩给一个参数加引号：只有字母数字和 `_./+@=,:-%` 的原样，别的用单引号括起来
/// （里面的单引号写成 `'\''`）。给人看的命令行、往 sh 里送的路径用。
pub fn sh_quote(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_./+@=,:-%".contains(c);
    match !text.is_empty() && text.chars().all(plain) {
        true => text.to_string(),
        false => format!("'{}'", text.replace('\'', "'\\''")),
    }
}

/// 把文字里地址的账号密码部分换成 `***`（`https://user:token@host/x` → `https://***@host/x`）。
/// 记活动、写日志、显示正在执行的命令时用：带凭据的远程地址不额外留存、不跟着复制出去。
/// `user@host:path` 这种 ssh 写法里没有密码，不动。
pub fn redact_urls(text: &str) -> std::borrow::Cow<'_, str> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(at) = rest.find("://") {
        let start = at + 3;
        let end = rest[start..]
            .find(|c: char| {
                c == '/' || c == '?' || c == '#' || c == '\'' || c == '"' || c.is_whitespace()
            })
            .map_or(rest.len(), |len| start + len);
        match rest[start..end].rfind('@') {
            Some(user) => {
                out.push_str(&rest[..start]);
                out.push_str("***");
                out.push_str(&rest[start + user..end]);
                changed = true;
            }
            None => out.push_str(&rest[..end]),
        }
        rest = &rest[end..];
    }
    match changed {
        true => {
            out.push_str(rest);
            std::borrow::Cow::Owned(out)
        }
        false => std::borrow::Cow::Borrowed(text),
    }
}

/// 指定仓库、暂存区、对象库位置的环境变量：起 git 前去掉（见 [`command`]）。
const INHERITED_REPO_ENV: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_QUARANTINE_PATH",
];

/// 构造在指定仓库里执行 git 的命令：统一的配置和环境变量，Windows 上不弹控制台窗口。
/// 标准输入输出由调用方设置。
pub fn command<S: AsRef<OsStr>>(repo: &Path, args: &[S]) -> Command {
    let mut cmd = Command::new(program());
    // 从父进程带来的仓库位置（在 git 钩子、别的 git 命令里启动的 kuaid 会带着）盖过 `-C`：
    // 读写会落到那个仓库上
    for key in INHERITED_REPO_ENV {
        cmd.env_remove(key);
    }
    cmd.arg("-C")
        .arg(repo)
        .args(CONFIG)
        .args(args)
        // 不让 git 在终端里等用户输入密码
        .env("GIT_TERMINAL_PROMPT", "0")
        // 只读操作不去抢 index.lock，免得和用户在终端里同时执行的 git 冲突
        .env("GIT_OPTIONAL_LOCKS", "0")
        // 输出接到管道时 git 默认每个提交刷新一次，20 万个提交就是 20 万次写；让它按块缓冲
        .env("GIT_FLUSH", "0")
        // 路径一律按字面理解：文件名里有 * 或 [ 也不当通配符
        .env("GIT_LITERAL_PATHSPECS", "1")
        // 没有终端可以开编辑器：要编辑说明的地方（合并、继续变基、挑拣）直接用现成的说明。
        // git 经 sh 启动编辑器，Git for Windows 自带的 sh 里也有 true
        .env("GIT_EDITOR", "true")
        // 它先于 `-c sequence.editor`：带着它，整理提交的清单就不是我们写的那份
        .env_remove("GIT_SEQUENCE_EDITOR");
    if let Some(extra) = EXTRA_ENV.get() {
        cmd.envs(extra.iter().map(|(k, v)| (k, v)));
    }
    cmd.envs(
        PROXY_ENV
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| (k, v)),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：图形程序调用 git 时不弹出控制台窗口
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// git 报的错里说原因的那一行：前面可能有警告，后面是「检查有没有权限」这类套话。
pub fn reason(stderr: &str) -> &str {
    let mut lines = (stderr.lines().map(str::trim)).filter(|line| !line.is_empty());
    let first = lines.clone().next().unwrap_or("git");
    lines
        .find(|line| {
            let head = line.split(':').next().unwrap_or_default();
            let head = head.to_lowercase();
            let step = ["cloning into", "from "]
                .iter()
                .any(|start| head.starts_with(start));
            !step && !["warning", "hint"].contains(&head.as_str())
        })
        .unwrap_or(first)
}

/// [`reason`] 写成一句，末尾没有句号：认得出的说是怎么回事，别的是 git 的原话。
pub fn explain(stderr: &str) -> String {
    let said = reason(stderr);
    let lower = said.to_lowercase();
    let has = |words: &[&str]| words.iter().all(|word| lower.contains(word));
    // GitHub 对没有的仓库先问用户名：说「认证失败」会让人去查密码，其实多半是地址写错了
    let missing = has(&["repository", "not found"])
        || has(&["does not appear to be a git repository"])
        || has(&["could not read username"]);
    let known = match missing {
        true => Some(tr("未找到仓库。请检查地址和访问权限。")),
        false => crate::git_hint::explain(said),
    };
    let heads = ["fatal: ", "error: ", "remote: "];
    let plain = heads.iter().find_map(|head| said.strip_prefix(head));
    let text = known.or(plain).unwrap_or(said);
    text.trim_end_matches(['。', '.']).to_string()
}

/// 在指定仓库里执行一条 git 命令，返回标准输出的原始字节；退出码不为 0 时报错。
pub fn run(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = command(repo, args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| spawn_error(err, args))?;
    if !out.status.success() {
        bail!(
            "{}",
            tf!(
                "git {join} 失败：{stderr}",
                join = args.join(" "),
                stderr = String::from_utf8_lossy(&out.stderr).trim()
            )
        );
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod explain_tests {
    use super::explain;

    #[test]
    fn 仓库访问不了的写成一句_认不出的是原话() {
        let missing = "未找到仓库。请检查地址和访问权限";
        for said in [
            "remote: Repository not found.\nfatal: repository 'https://github.com/a/b/' not found",
            "fatal: repository 'https://git.acme.dev/a/b/' not found",
            "Cloning into 'b'...\nfatal: '/srv/b' does not appear to be a git repository",
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        ] {
            assert_eq!(explain(said), missing, "{said}");
        }
        let away = "fatal: unable to access 'https://h/': Could not resolve host: h";
        assert_eq!(
            explain(away),
            "无法连接远程仓库。请检查网络、代理和远程地址"
        );
        assert_eq!(explain("warning: x\nfatal: 奇怪的错误.\n"), "奇怪的错误");
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::{is_missing, missing, spawn_error};
    use std::io::{Error, ErrorKind};

    #[test]
    fn 找不到_git_时说要装什么() {
        let err = spawn_error(Error::from(ErrorKind::NotFound), &["status"]);
        assert_eq!(err.to_string(), missing());
        assert!(missing().contains("2.31"));
        assert!(is_missing(&err));
        // 外面包了一层说明也认得出；只是话一样的不算
        assert!(is_missing(&err.context("读取仓库状态失败")));
        assert!(!is_missing(&anyhow::anyhow!("{}", missing())));
    }

    #[test]
    fn 别的错照原样带上命令() {
        let err = spawn_error(Error::from(ErrorKind::PermissionDenied), &["log", "-1"]);
        assert!(format!("{err:#}").contains("git log -1"));
        assert!(!is_missing(&err));
    }
}

#[cfg(test)]
mod version_tests {
    use super::{MIN_VERSION, parse_version, too_old};

    #[test]
    fn 比最低版本旧的才算旧() {
        assert_eq!(
            too_old(parse_version("git version 2.25.1")).as_deref(),
            Some("2.25.1")
        );
        assert_eq!(
            too_old(parse_version("git version 2.30.9")).as_deref(),
            Some("2.30.9")
        );
        assert_eq!(too_old(Some(MIN_VERSION)), None);
        assert_eq!(too_old(parse_version("git version 2.34.1")), None);
        assert_eq!(too_old(parse_version("git version 2.53.0.windows.1")), None);
        // 认不出版本的不拦
        assert_eq!(too_old(parse_version("未找到 git")), None);
        assert_eq!(too_old(None), None);
    }
}

#[cfg(test)]
mod redact_tests {
    use super::redact_urls;

    #[test]
    fn 地址里的账号密码换成星号() {
        assert_eq!(
            redact_urls("git remote add origin https://user:tok3n@example.com/a/b.git"),
            "git remote add origin https://***@example.com/a/b.git"
        );
        // 只有令牌（当用户名用）的也遮
        assert_eq!(
            redact_urls("fatal: 'https://ghp_x@github.com/o/r' x http://h/p"),
            "fatal: 'https://***@github.com/o/r' x http://h/p"
        );
        // 没有账号密码的、ssh 写法的不动
        assert!(matches!(
            redact_urls("git@github.com:o/r.git https://example.com/a@b"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(redact_urls("ssh://me@host:22/x"), "ssh://***@host:22/x");
    }
}

#[cfg(test)]
mod env_tests {
    use super::{INHERITED_REPO_ENV, command};
    use std::path::Path;

    /// 父进程带来的仓库位置不传给 git（盖过 `-C`）；我们自己设的照设。
    #[test]
    fn 不带父进程的仓库位置() {
        let cmd = command(Path::new("."), &["status"]);
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.contains(&("GIT_SEQUENCE_EDITOR".as_ref(), None)));
        for key in INHERITED_REPO_ENV {
            assert!(
                envs.iter().any(|(k, v)| *k == key && v.is_none()),
                "{key} 没去掉"
            );
        }
        assert!((envs.iter()).any(|(k, v)| *k == "GIT_LITERAL_PATHSPECS" && v.is_some()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 报的错里挑说原因的那一行() {
        let said =
            "warning: x\n\nfatal: 'up' does not appear to be a git repository\nPlease make sure";
        let found = reason(said);
        assert_eq!(found, "fatal: 'up' does not appear to be a git repository");
        let said = "Cloning into 'a'...\nfatal: unable to access 'https://example.com/a/'";
        assert!(reason(said).starts_with("fatal"));
        assert_eq!(reason("warning: only"), "warning: only");
        assert_eq!(reason(""), "git");
    }
}
