//! 工作树（`git worktree`）：同一个仓库的另一份工作目录，可以同时检出不同的分支。
//! 这里是读清单和各条命令的参数，以及路径怎么比、怎么写短。

/// `git worktree list` 里的一个工作树。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Worktree {
    /// 工作树的目录，git 给的写法（Windows 上也是正斜杠）
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// 检出的分支（去掉了 `refs/heads/`）；分离的 HEAD、裸仓库没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
    /// 锁定了：清理时不会移除。值是锁定时写的原因，可以是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<String>,
    /// 目录已经不在了，`git worktree prune` 会清掉它的记录。值是 git 说的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prunable: Option<String>,
    /// 清单里的第一个：主工作树
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub main: bool,
}

impl Worktree {
    /// 目录名：工作树显示的名字。
    pub fn name(&self) -> &str {
        let path = self.path.trim_end_matches(['/', '\\']);
        path.rsplit(['/', '\\']).next().unwrap_or(path)
    }
}

/// git 这个版本的 `worktree list` 有没有 `-z`（2.36 起）。
pub fn has_nul(git: Option<(u32, u32, u32)>) -> bool {
    git.is_some_and(|version| version >= (2, 36, 0))
}

/// 读清单的参数。`nul`（见 [`has_nul`]）：字段用 NUL 分开，目录名里有换行也读得对；
/// 更老的 git（Ubuntu 22.04 自带的 2.34）没有，按行读（续行见 [`parse`]）。
pub fn list_args(nul: bool) -> Vec<String> {
    let mut args: Vec<String> = ["worktree", "list", "--porcelain"]
        .map(String::from)
        .to_vec();
    if nul {
        args.push("-z".into());
    }
    args
}

/// 读 `repo` 的工作树清单：这台电脑的 git 认 `-z` 的用它（见 [`has_nul`]），老的按行读。各处列工作树
/// 都用它，不各自定读法。
pub fn read(repo: &std::path::Path) -> anyhow::Result<Vec<Worktree>> {
    let nul = has_nul(crate::git::local_version());
    let args = list_args(nul);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(parse(&crate::git::run(repo, &args)?, nul))
}

/// 解析 [`list_args`] 的输出：一个工作树一段，一个字段一行（`nul` 时以 NUL 结尾），
/// 段和段之间空一个字段。
///
/// 按行读时，老的 git 把目录名、锁定和可清理的原因里的换行原样输出。那时的字段只有下面认的
/// 这几种，认不出的一行就是上一个字段的续行：接回去，不然截断的路径可能正好是另一个工作树的，
/// 删除、锁定就作用到那一个上了。
pub fn parse(out: &[u8], nul: bool) -> Vec<Worktree> {
    let text = String::from_utf8_lossy(out);
    let fields: Vec<&str> = match nul {
        true => text.split('\0').collect(),
        false => text.lines().collect(),
    };
    let mut list: Vec<Worktree> = Vec::new();
    // 上一个认得的字段（续行接在它后面）
    let mut last = "";
    for line in fields {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let known = matches!(
            key,
            "worktree" | "HEAD" | "branch" | "detached" | "bare" | "locked" | "prunable" | ""
        );
        if !nul && !known {
            if let Some(tree) = list.last_mut() {
                let field = match last {
                    "worktree" => Some(&mut tree.path),
                    "locked" => tree.locked.as_mut(),
                    "prunable" => tree.prunable.as_mut(),
                    _ => None,
                };
                if let Some(field) = field {
                    field.push('\n');
                    field.push_str(line);
                }
            }
            continue;
        }
        last = key;
        if key == "worktree" {
            list.push(Worktree {
                path: value.to_string(),
                main: list.is_empty(),
                ..Default::default()
            });
            continue;
        }
        let Some(tree) = list.last_mut() else {
            continue;
        };
        match key {
            "HEAD" => tree.head = Some(value.to_string()),
            "branch" => {
                let name = value.strip_prefix("refs/heads/").unwrap_or(value);
                tree.branch = Some(name.to_string());
            }
            "bare" => tree.bare = true,
            "locked" => tree.locked = Some(value.to_string()),
            "prunable" => tree.prunable = Some(value.to_string()),
            _ => {}
        }
    }
    list
}

/// 新建工作树时检出什么。
pub enum Checkout<'a> {
    /// 新建一个分支，从 `base`（分支、标签、提交）开始
    NewBranch { name: &'a str, base: &'a str },
    /// 检出已有的分支
    Branch(&'a str),
}

/// 位置、基准都是用户在对话框里填的：放在 `--` 后面，以 `-` 开头也不会被当成选项。
pub fn add_args(path: &str, checkout: Checkout) -> Vec<String> {
    let mut args = vec!["worktree".to_string(), "add".to_string()];
    match checkout {
        Checkout::NewBranch { name, base } => {
            args.extend(["-b", name, "--", path].map(String::from));
            if !base.is_empty() {
                args.push(base.to_string());
            }
        }
        Checkout::Branch(name) => args.extend(["--", path, name].map(String::from)),
    }
    args
}

/// 移除工作树。有没提交的改动、没跟踪的文件时 git 不肯移除，`force` 才行。
pub fn remove_args(path: &str, force: bool) -> Vec<String> {
    let mut args = vec!["worktree".to_string(), "remove".to_string()];
    if force {
        args.push("--force".into());
    }
    args.extend(["--".to_string(), path.to_string()]);
    args
}

/// 清掉目录已经不在的工作树的记录。
pub fn prune_args() -> Vec<String> {
    ["worktree", "prune"].map(String::from).to_vec()
}

pub fn lock_args(path: &str, lock: bool) -> Vec<String> {
    let verb = if lock { "lock" } else { "unlock" };
    ["worktree", verb, "--", path].map(String::from).to_vec()
}

/// 路径统一成正斜杠、去掉结尾的斜杠；Windows 的路径（带盘符）不分大小写，转成小写。
fn canonical(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_end_matches('/');
    let windows = path.as_bytes().get(1) == Some(&b':');
    match windows {
        true => path.to_lowercase(),
        false => path.to_string(),
    }
}

/// 两个路径是不是同一个目录（斜杠的方向、结尾的斜杠、Windows 上的大小写不算区别）。
pub fn same_path(a: &str, b: &str) -> bool {
    canonical(a) == canonical(b)
}

/// 目录 `dir` 是不是在 `root` 里（就是它或者在它下面），比法同 [`same_path`]。
pub fn inside(dir: &str, root: &str) -> bool {
    let (dir, root) = (canonical(dir), canonical(root));
    dir == root || (dir.strip_prefix(&root)).is_some_and(|rest| rest.starts_with('/'))
}

/// 新建工作树默认放在哪：仓库旁边的 `<仓库>.worktrees/<名字>`，名字是分支名把斜杠换成横线。
/// 分隔符跟着仓库路径的写法。
pub fn default_path(repo: &str, branch: &str) -> String {
    let root = repo.trim_end_matches(['/', '\\']);
    in_dir(&format!("{root}.worktrees"), branch)
}

/// 新工作树放在目录 `dir` 下时的位置：`dir/<名字>`，名字同 [`default_path`]。分隔符跟着 `dir` 的写法。
pub fn in_dir(dir: &str, branch: &str) -> String {
    let dir = dir.trim_end_matches(['/', '\\']);
    let sep = if dir.contains('\\') { '\\' } else { '/' };
    let name: String = branch
        .trim()
        .chars()
        .map(|c| if matches!(c, '/' | '\\') { '-' } else { c })
        .collect();
    format!("{dir}{sep}{name}")
}

/// 新建会话时新开的工作树（`chat.open`、`term.open` 的 `worktree`，能力 `worktree`）：kuaid 按仓库的
/// 设置（[`crate::store::WorktreeSetup`]）建好、拷文件，会话开在里面，准备命令先在会话里运行。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NewWorktree {
    /// 新分支的名字
    pub branch: String,
    /// 从哪个提交开
    #[serde(default)]
    pub base: crate::tasks::WorktreeBase,
}

/// 为会话新建的工作树（[`crate::protocol::TermInfo::made`]）：会话结束时按仓库的设置删、问或留着。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Made {
    /// 仓库（主工作树）
    pub repo: String,
    pub path: String,
    pub branch: String,
    /// 开出来的那个提交
    pub base: String,
}

/// 为会话新建的工作树现在怎样（`worktree.status`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Status {
    /// 目录还在
    #[serde(default)]
    pub exists: bool,
    /// 没提交的文件（改了的、没跟踪的）
    #[serde(default)]
    pub changed: u32,
    /// 分支上开出来以后的提交
    #[serde(default)]
    pub commits: u32,
    /// 这些提交都推送了
    #[serde(default)]
    pub pushed: bool,
    /// 不在任何分支、标签上的提交（分离了 `HEAD` 以后提交的）：删了工作树就找不到了
    #[serde(default)]
    pub loose: u32,
}

/// 仓库的一个工作树（`worktree.list`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Row {
    pub path: String,
    /// 检出的分支；分离的 HEAD 是空的
    #[serde(default)]
    pub branch: String,
    /// 主工作树
    #[serde(default)]
    pub main: bool,
    /// 目录已经没了
    #[serde(default)]
    pub gone: bool,
    /// 没提交的文件
    #[serde(default)]
    pub changed: u32,
}

/// 没设过「复制的文件」的仓库，新工作树默认带上的：各层目录里被 Git 忽略的 `.env`、`.env.local` 这些
pub const ENV_FILES: &str = ".env*";

/// 拷贝的文件的模式对不对得上路径（相对仓库根、正斜杠）：`*` 是一段里任意几个字，`?` 是一个字，
/// `**` 可以跨几段；没有斜杠的模式只比最后一段（哪一层的都算）。
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern
        .trim()
        .trim_start_matches("./")
        .trim_end_matches('/');
    let path = path.trim_end_matches('/');
    let (pattern, path) = match pattern.contains('/') {
        true => (pattern.trim_start_matches('/'), path),
        false => (pattern, path.rsplit('/').next().unwrap_or(path)),
    };
    let (p, s): (Vec<char>, Vec<char>) = (pattern.chars().collect(), path.chars().collect());
    wild(&p, &s)
}

fn wild(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => {
            // `**`：后面的斜杠一起算（`a/**/b` 也对得上 `a/b`），接着的部分从一段的开头对
            let rest = &p[2..];
            let rest = rest.strip_prefix(&['/']).unwrap_or(rest);
            (0..=s.len()).any(|i| (i == 0 || s[i - 1] == '/') && wild(rest, &s[i..]))
        }
        Some('*') => (0..=s.len())
            .take_while(|&i| i == 0 || s[i - 1] != '/')
            .any(|i| wild(&p[1..], &s[i..])),
        Some('?') => s.first().is_some_and(|&c| c != '/') && wild(&p[1..], &s[1..]),
        Some(c) => s.first() == Some(c) && wild(&p[1..], &s[1..]),
    }
}

/// 工作树的位置写短一点：仓库里面的写相对路径，仓库旁边的写 `../…`，别处的原样。
pub fn short_path(path: &str, repo: &str) -> String {
    // 按一级一级的目录比（比法同 [`canonical`]），拼的是原来的写法（保留大小写）：转小写会改字节数，
    // 按字节位置截原串可能截在一个字的中间
    let original = path.replace('\\', "/");
    let original = original.trim_end_matches('/');
    let parts: Vec<&str> = original.split('/').collect();
    let root = canonical(repo);
    let root: Vec<&str> = root.split('/').collect();
    let windows = original.as_bytes().get(1) == Some(&b':');
    let same = |part: &str, want: &str| match windows {
        true => part.to_lowercase() == want,
        false => part == want,
    };
    // 前 `n` 级和仓库的前 `n` 级一样，后面还有
    let under = |n: usize| {
        n > 0 && n <= root.len() && parts.len() > n && (0..n).all(|i| same(parts[i], root[i]))
    };
    // 就是仓库自己：原样给
    if parts.len() == root.len() && (0..root.len()).all(|i| same(parts[i], root[i])) {
        return original.to_string();
    }
    if under(root.len()) {
        return parts[root.len()..].join("/");
    }
    if root.len() > 1 && under(root.len() - 1) {
        return format!("../{}", parts[root.len() - 1..].join("/"));
    }
    original.to_string()
}

/// 这个工作树是哪个命令行工具建的（按它们放工作树的目录认，程序表的
/// [`crate::program::Spec::worktrees`]）；认不出来没有。
pub fn made_by(path: &str) -> Option<&'static str> {
    let path = path.replace('\\', "/");
    crate::program::Program::all()
        .find(|program| program.worktrees.is_some_and(|dir| path.contains(dir)))
        .map(|program| program.spec().name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真的 git：读出主工作树和加的那个；目录名里像字段的一段（Unix 上带换行）不被当成字段。
    #[test]
    fn 读工作树清单() {
        let dir = std::env::temp_dir().join(format!("fr-worktree-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| crate::git::run(&repo, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "1",
        ]);
        let name = match cfg!(unix) {
            true => "a\nbranch refs/heads/x",
            false => "a branch refs heads x",
        };
        let tree = dir.join(name);
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            &tree.to_string_lossy(),
        ]);
        let trees = read(&repo).unwrap();
        assert_eq!(trees.len(), 2, "{trees:?}");
        assert!(trees[0].main);
        // 照 git 报的主工作树写法比：CI 上临时目录是 8.3 短名（`RUNNER~1`），git 报的是长名
        let parent = trees[0].path.rsplit_once('/').map_or("", |(dir, _)| dir);
        assert!(
            same_path(&trees[1].path, &format!("{parent}/{name}")),
            "{trees:?}"
        );
        assert_eq!(trees[1].branch.as_deref(), Some("side"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 拷贝的模式() {
        assert!(glob_match(".env*", ".env"));
        assert!(glob_match(".env*", ".env.local"));
        assert!(
            glob_match(".env*", "web/.env.local"),
            "没有斜杠的哪一层都算"
        );
        assert!(!glob_match(".env*", "env"));
        assert!(glob_match("config/local.json", "config/local.json"));
        assert!(glob_match("/config/*.json", "config/a.json"));
        assert!(
            !glob_match("config/*.json", "config/sub/a.json"),
            "* 不跨段"
        );
        assert!(glob_match("config/**/*.json", "config/sub/a.json"));
        assert!(glob_match("config/**/a.json", "config/a.json"));
        assert!(!glob_match("config/**/b.json", "config/ab.json"));
        assert!(glob_match("data/", "data"));
        assert!(glob_match("密钥?.txt", "密钥1.txt"));
        assert_eq!(in_dir("D:\\wt\\", "kuai/fix"), "D:\\wt\\kuai-fix");
        assert_eq!(
            default_path("/r/app", "kuai/fix"),
            "/r/app.worktrees/kuai-fix"
        );
    }

    #[test]
    fn 解析清单() {
        let out = "worktree /data/app\n\
                   HEAD a41c9e0000000000000000000000000000000000\n\
                   branch refs/heads/main\n\
                   \n\
                   worktree /data/app.worktrees/feat-login\n\
                   HEAD 9c2e1a7000000000000000000000000000000000\n\
                   branch refs/heads/feat/login\n\
                   locked 正在评审\n\
                   \n\
                   worktree /home/me/.codex/worktrees/a41c/app\n\
                   HEAD 3e7e7e6000000000000000000000000000000000\n\
                   detached\n\
                   \n\
                   worktree /tmp/review-0412\n\
                   HEAD 77d0b15000000000000000000000000000000000\n\
                   branch refs/heads/review/0412\n\
                   prunable gitdir file points to non-existent location\n\
                   \n\
                   worktree /data/locked-no-reason\n\
                   HEAD 77d0b15000000000000000000000000000000000\n\
                   detached\n\
                   locked\n";
        let list = parse(out.as_bytes(), false);
        assert_eq!(list.len(), 5);
        assert!(list[0].main && !list[1].main);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list[1].branch.as_deref(), Some("feat/login"));
        assert_eq!(list[1].locked.as_deref(), Some("正在评审"));
        assert_eq!(list[1].name(), "feat-login");
        assert_eq!(list[2].branch, None);
        assert_eq!(
            list[2].head.as_deref(),
            Some("3e7e7e6000000000000000000000000000000000")
        );
        assert!(list[3].prunable.is_some() && list[3].locked.is_none());
        assert_eq!(list[4].locked.as_deref(), Some(""));
        assert!(parse(b"", false).is_empty());
        assert!(parse(b"", true).is_empty());
    }

    #[test]
    fn 用nul分开时目录名里有换行也读得对() {
        let out = b"worktree /srv/main\0HEAD abc\0branch refs/heads/main\0\0\
                    worktree /srv/a\nb\0HEAD def\0detached\0locked\0\0";
        let list = parse(out, true);
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].path, "/srv/a\nb");
        assert_eq!(list[1].locked.as_deref(), Some(""));
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list_args(true).last().map(String::as_str), Some("-z"));
        assert!(has_nul(Some((2, 36, 0))) && !has_nul(Some((2, 34, 1))) && !has_nul(None));
    }

    #[test]
    fn 按行读时目录名和原因里的换行接回去() {
        // git 2.34 的输出：目录名、锁定的原因里的换行原样输出
        let out = "worktree /srv/main\nHEAD abc\nbranch refs/heads/main\n\n\
                   worktree /srv/main\nfoo\nHEAD def\nbranch refs/heads/nl\nlocked 第一行\n第二行\n\n\
                   worktree /srv/x\nHEAD 123\ndetached\nprunable gitdir file points to\nnowhere\n";
        let list = parse(out.as_bytes(), false);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].path, "/srv/main");
        assert_eq!(list[1].path, "/srv/main\nfoo");
        assert_eq!(list[1].branch.as_deref(), Some("nl"));
        assert_eq!(list[1].locked.as_deref(), Some("第一行\n第二行"));
        assert_eq!(
            list[2].prunable.as_deref(),
            Some("gitdir file points to\nnowhere")
        );
        // 用 NUL 分开时认不出的字段不管（新版本的 git 可能多出字段）
        let list = parse(b"worktree /srv/a\0HEAD abc\0new-field x\0\0", true);
        assert_eq!(list[0].path, "/srv/a");
    }

    #[test]
    fn 裸仓库() {
        let list = parse(
            b"worktree /srv/repo.git\nbare\n\nworktree /srv/wt\nHEAD abc\nbranch refs/heads/x\n",
            false,
        );
        assert!(list[0].bare && list[0].main && list[0].head.is_none());
        assert_eq!(list[1].branch.as_deref(), Some("x"));
    }

    #[test]
    fn 命令的参数() {
        let new = Checkout::NewBranch {
            name: "feat/x",
            base: "main",
        };
        assert_eq!(
            add_args("/w/x", new),
            ["worktree", "add", "-b", "feat/x", "--", "/w/x", "main"]
        );
        let from_head = Checkout::NewBranch {
            name: "feat/x",
            base: "",
        };
        assert_eq!(
            add_args("/w/x", from_head),
            ["worktree", "add", "-b", "feat/x", "--", "/w/x"]
        );
        assert_eq!(
            add_args("/w/x", Checkout::Branch("fix/y")),
            ["worktree", "add", "--", "/w/x", "fix/y"]
        );
        assert_eq!(
            remove_args("/w/x", false),
            ["worktree", "remove", "--", "/w/x"]
        );
        assert_eq!(
            remove_args("/w/x", true),
            ["worktree", "remove", "--force", "--", "/w/x"]
        );
        assert_eq!(lock_args("/w/x", true), ["worktree", "lock", "--", "/w/x"]);
        assert_eq!(
            lock_args("/w/x", false),
            ["worktree", "unlock", "--", "/w/x"]
        );
    }

    #[test]
    fn 路径怎么比() {
        assert!(same_path("C:/Users/Me/repo", r"c:\users\me\repo\"));
        assert!(same_path("/data/repo/", "/data/repo"));
        // Linux 上大小写不同是两个目录
        assert!(!same_path("/data/Repo", "/data/repo"));
    }

    #[test]
    fn 默认放在仓库旁边() {
        assert_eq!(
            default_path("/data/app/", "feat/login"),
            "/data/app.worktrees/feat-login"
        );
        assert_eq!(
            default_path(r"C:\src\kuai", "fix/a/b"),
            r"C:\src\kuai.worktrees\fix-a-b"
        );
    }

    #[test]
    fn 位置写短() {
        let repo = "/data/platform/app";
        assert_eq!(short_path(repo, repo), repo);
        assert_eq!(
            short_path("/data/platform/app/.claude/worktrees/fix", repo),
            ".claude/worktrees/fix"
        );
        assert_eq!(
            short_path("/data/platform/app.worktrees/feat-login", repo),
            "../app.worktrees/feat-login"
        );
        assert_eq!(short_path("/tmp/review", repo), "/tmp/review");
        // Windows：斜杠方向、大小写不一样也认得出来，显示的保留原来的大小写
        assert_eq!(
            short_path("C:/Src/Kuai.worktrees/Feat-X", r"c:\src\kuai"),
            "../Kuai.worktrees/Feat-X"
        );
        // 转小写改了字节数的字（Ω 少一个字节、Ⱥ 多一个）：按目录比，不按字节位置截
        assert_eq!(short_path("C:/Ω/Ⱥb", "c:/Ω"), "Ⱥb");
        assert_eq!(
            short_path("C:/K/Ω.worktrees/Ⱥ", "c:/k/ω"),
            "../Ω.worktrees/Ⱥ"
        );
        assert_eq!(short_path("C:/Ω", "c:/ω"), "C:/Ω");
    }

    #[test]
    fn 哪个工具建的() {
        assert_eq!(
            made_by("/data/repo/.claude/worktrees/fix-timeout"),
            Some("Claude Code")
        );
        assert_eq!(
            made_by(r"C:\Users\Me\.codex\worktrees\a41c\repo"),
            Some("Codex")
        );
        assert_eq!(made_by("/data/repo.worktrees/x"), None);
    }

    #[test]
    fn 在不在目录里() {
        assert!(inside("/a/b.worktrees/x/src", "/a/b.worktrees/x"));
        assert!(inside("/a/b.worktrees/x/", "/a/b.worktrees/x"));
        assert!(!inside("/a/b.worktrees/x-2", "/a/b.worktrees/x"));
        assert!(inside("C:\\Src\\App\\lib", "c:/src/app"));
        assert!(!inside("/A/b", "/a"));
    }
}
