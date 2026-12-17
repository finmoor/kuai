//! 克隆、新建项目用的纯计算：从地址取名字、拼路径、文件夹名的检查、失败的说明（电脑版、网页共用）。

use crate::i18n::tr;
use crate::operation::OpItem;
use crate::tf;

/// 从地址里取仓库名：最后一段，去掉 `.git`。
pub fn repo_name(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty()).then(|| name.to_string())
}

/// 本机只写了盘符（`D:`）时补成盘的根目录：`git -C D:` 进的是那个盘的「当前目录」，
/// 和预览里拼出来的 `D:\名字` 不是一个地方。
pub fn drive_root(path: &str) -> String {
    match bare_drive(path) {
        true => format!("{path}\\"),
        false => path.to_string(),
    }
}

/// 只写了盘符（`D:`）。
fn bare_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 主机上的位置换成 git -C 认得的写法：`~` 换成主目录，Windows 主机只写了盘符的补成盘的根目录
/// （和本机、主机的目录浏览器一样）。
pub fn host_dir(path: &str, hello: &crate::protocol::Hello) -> String {
    let path = expand_home(path, &hello.home);
    match hello.os == "windows" && bare_drive(&path) {
        true => format!("{path}/"),
        false => path,
    }
}

/// 服务器上的 `~`、`~/…` 换成主目录 `home`：git -C 不展开 `~`（目录浏览器里能用，这里也要能用）。
pub fn expand_home(path: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if path == "~" {
        return home.to_string();
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => format!("{home}/{rest}"),
        None => path.to_string(),
    }
}

/// 目录和文件夹名拼成完整路径。本机用反斜杠，服务器上用斜杠。
pub fn join(parent: &str, name: &str, local: bool) -> String {
    // Windows 本机用反斜杠，别的（服务器上的、Linux 本机）用正斜杠
    let separator = if local && cfg!(windows) { '\\' } else { '/' };
    // 反斜杠只在 Windows 的路径里是分隔符（本机是 Windows，或者写着盘符的 Windows 主机）；Linux 上
    // 它是名字里的一个字，裁掉的话拼出来的和交给 git 的不是同一个目录，中止时会清理错地方
    let windows = (local && cfg!(windows)) || parent.as_bytes().get(1) == Some(&b':');
    let trimmed = match windows {
        true => parent.trim_end_matches(['/', '\\']),
        false => parent.trim_end_matches('/'),
    };
    // 根目录（`/`、`C:\`）去掉尾巴后会变空或只剩盘符，补回分隔符
    format!("{trimmed}{separator}{name}")
}

/// 文件夹名不能用时的说明。
pub fn name_error(name: &str) -> Option<String> {
    if name.is_empty() {
        Some(tr("请填写文件夹名称").into())
    } else if name == "."
        || name == ".."
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        Some(tr("名称不能包含 / \\ : * ? \" < > |。路径请填在「存放位置」。").into())
    } else {
        None
    }
}

pub fn exists_text(target: &str) -> String {
    tf!("{target} 不为空。请更换名称或删除该目录。", target)
}

/// 克隆失败的中文说明，后面附上 git 的原话。
pub fn explain(err: &str, target: &str) -> String {
    let lower = err.to_lowercase();
    let reason = if lower.contains("already exists and is not an empty directory") {
        Some(exists_text(target))
    } else if lower.contains("repository not found")
        || lower.contains("does not appear to be a git repository")
        || lower.contains("does not exist")
    {
        Some(tr("未找到仓库。请检查地址和访问权限。").to_string())
    } else if lower.contains("no such file or directory") || lower.contains("cannot find the path")
    {
        Some(tr("存放位置不存在。请选择或创建目录。").to_string())
    } else {
        crate::git_hint::explain(err).map(str::to_string)
    };
    match reason {
        Some(reason) => format!("{reason}\n\n{err}"),
        None => err.to_string(),
    }
}

/// 报错的最后几行，去掉被回车刷新掉的进度。
fn tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|line| {
            line.trim_end_matches('\r')
                .rsplit('\r')
                .next()
                .unwrap_or(line)
        })
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(6)..].join("\n")
}

/// 没克隆成时给人看的：kuaid 说的原因，不然是 git 最后说的几行。
pub fn failure_text(item: &OpItem) -> String {
    if let Some(text) = item.message.as_deref().filter(|text| !text.is_empty()) {
        return text.to_string();
    }
    let step = item.steps.last();
    let said = step.and_then(|step| step.said.clone());
    tail(&said.unwrap_or_else(|| step.map(|step| step.stderr.clone()).unwrap_or_default()))
}

/// 项目名称有什么不对（空的不算：还没填）；没问题是 None。
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name == "." || name == ".." {
        return Some(tr("名称不能是 . 或 .."));
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Some(tr("名称不能包含 / \\ : * ? \" < > |"));
    }
    None
}

/// 位置 `parent` 下已有的 `existing` 和要建的 `name` 算不算重名：Windows 的位置（盘符、`\\` 开头的
/// 网络路径）不分大小写，别的按原样比。拿不准的（不分大小写的其他盘）由建文件夹的结果兜底。
pub fn same_name(parent: &str, existing: &str, name: &str) -> bool {
    let windows = parent.as_bytes().get(1) == Some(&b':') || parent.starts_with("\\\\");
    match windows {
        true => existing.to_lowercase() == name.to_lowercase(),
        false => existing == name,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        drive_root, expand_home, explain, host_dir, join, name_error, name_problem, repo_name,
        same_name,
    };

    #[test]
    fn 只写盘符的补成根目录_服务器上的波浪号换成主目录() {
        // Windows 主机上一样补：预览里的和交给 kuaid 的是同一个地方
        let hello = |os: &str| crate::protocol::Hello {
            os: os.into(),
            home: "/home/me".into(),
            ..Default::default()
        };
        assert_eq!(host_dir("D:", &hello("windows")), "D:/");
        assert_eq!(join(&host_dir("D:", &hello("windows")), "r", false), "D:/r");
        assert_eq!(host_dir("D:", &hello("linux")), "D:");
        assert_eq!(host_dir("~/src", &hello("linux")), "/home/me/src");
        assert_eq!(drive_root("D:"), r"D:\");
        assert_eq!(drive_root(r"D:\work"), r"D:\work");
        assert_eq!(drive_root("/home"), "/home");
        assert_eq!(expand_home("~", "/home/me"), "/home/me");
        assert_eq!(expand_home("~/src", "/home/me/"), "/home/me/src");
        assert_eq!(expand_home("/opt/~x", "/home/me"), "/opt/~x");
        assert_eq!(expand_home("~other/x", "/home/me"), "~other/x");
    }

    #[test]
    fn 从地址里取仓库名() {
        let name = |url: &str| repo_name(url);
        assert_eq!(
            name("git@example.com:team/project.git").as_deref(),
            Some("project")
        );
        assert_eq!(name("https://example.com/a/b/").as_deref(), Some("b"));
        assert_eq!(name("git@example.com:solo.git").as_deref(), Some("solo"));
        assert_eq!(name(r"C:\repos\origin.git").as_deref(), Some("origin"));
        assert_eq!(name("  "), None);
    }

    #[test]
    fn 拼出克隆到的路径() {
        #[cfg(windows)]
        assert_eq!(join(r"C:\work\", "app", true), r"C:\work\app");
        #[cfg(not(windows))]
        assert_eq!(join("/home/me/", "app", true), "/home/me/app");
        assert_eq!(join("/home/me", "app", false), "/home/me/app");
        assert_eq!(join("/", "app", false), "/app");
        // Linux 上名字里的反斜杠不是分隔符；Windows 主机上的照样裁
        assert_eq!(join(r"/data/a\", "app", false), r"/data/a\/app");
        assert_eq!(join(r"D:\work\", "app", false), "D:\\work/app");
    }

    #[test]
    fn 文件夹名只能是一个名字() {
        assert!(name_error("my-app.v2").is_none());
        for bad in ["", "a/b", r"a\b", "..", "a:b", "what?"] {
            assert!(name_error(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn 目标已存在时说人话() {
        let text = explain(
            "fatal: destination path 'app' already exists and is not an empty directory.",
            "/home/me/app",
        );
        assert!(text.starts_with("/home/me/app 不为空"), "{text}");
        assert!(text.contains("destination path"), "{text}");
        // 认不出来的原样显示
        assert_eq!(explain("fatal: 奇怪的错误", "/x"), "fatal: 奇怪的错误");
    }

    #[test]
    fn 重名_windows_的位置不分大小写_别的按原样比() {
        assert!(same_name("C:\\Users\\me", "App", "app"));
        assert!(same_name("C:/Users/me", "项目", "项目"));
        assert!(same_name("\\\\nas\\share", "App", "APP"));
        assert!(
            !same_name("/home/me", "App", "app"),
            "Linux 上大小写不同是两个名字"
        );
        assert!(same_name("/home/me", "app", "app"));
    }

    #[test]
    fn 项目名称里不能有路径的字符() {
        assert!(name_problem("my-app").is_none());
        assert!(name_problem("中文项目").is_none());
        assert!(name_problem("a/b").is_some());
        assert!(name_problem("a\\b").is_some());
        assert!(name_problem("..").is_some());
        assert!(name_problem("x:y").is_some());
    }
}
