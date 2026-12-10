//! 把一个路径加到仓库根目录的 `.gitignore`（kuaid 写，见 `repo.ignore.add`）。

use std::io::Write as _;
use std::path::Path;

/// 在 `root`（仓库根目录）的 `.gitignore` 末尾加一行 `path`（相对仓库根，`git status` 给的那种）的
/// 规则，原来最后一行没换行的先补上。`.gitignore` 是符号链接、不是普通文件时不写（会顺着链接写到
/// 仓库外面去）。没成时是给人看的原因。
pub fn append(root: &Path, path: &str) -> Result<(), String> {
    let file = root.join(".gitignore");
    match file.symlink_metadata() {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(crate::i18n::tr(".gitignore 非普通文件或为符号链接，未修改。").into());
        }
        _ => {}
    }
    let old = match std::fs::read(&file) {
        Ok(old) => old,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err.to_string()),
    };
    let mut line = Vec::new();
    if old.last().is_some_and(|b| *b != b'\n') {
        line.push(b'\n');
    }
    line.extend_from_slice(pattern(path).as_bytes());
    line.push(b'\n');
    (std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file))
    .and_then(|mut out| out.write_all(&line))
    .map_err(|err| err.to_string())
}

/// [`append`] 给人看的写法（活动记录、失败的详情）：等价的 shell 命令。
pub fn shown(path: &str) -> String {
    format!(
        "echo {} >> .gitignore",
        crate::git::sh_quote(&pattern(path))
    )
}

/// 路径对应的忽略规则：开头加 `/` 表示从仓库根算起，通配符按字面转义。
pub fn pattern(path: &str) -> String {
    let mut rule = String::with_capacity(path.len() + 2);
    rule.push('/');
    for ch in path.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']') {
            rule.push('\\');
        }
        rule.push(ch);
    }
    // 行尾的空格要转义，否则会被忽略
    if rule.ends_with(' ') {
        rule.insert(rule.len() - 1, '\\');
    }
    rule
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 给人看的写法() {
        assert_eq!(shown("target/"), "echo /target/ >> .gitignore");
        assert_eq!(shown("a b's.txt"), r"echo '/a b'\''s.txt' >> .gitignore");
    }

    #[test]
    fn 规则从根算起并转义通配符() {
        assert_eq!(pattern("target/"), "/target/");
        assert_eq!(pattern("a [1].txt"), r"/a \[1\].txt");
        assert_eq!(pattern("笔记*.md"), r"/笔记\*.md");
        assert_eq!(pattern("x "), r"/x\ ");
    }

    #[test]
    fn 追加到gitignore并且生效() {
        let dir = std::env::temp_dir().join(format!("fr-ignore-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::git::run(&dir, &["init", "-q"]).unwrap();
        // 原来的 .gitignore 末尾没有换行
        std::fs::write(dir.join(".gitignore"), "*.log").unwrap();
        std::fs::write(dir.join("a [1].txt"), "x").unwrap();
        std::fs::write(dir.join("新文件.txt"), "x").unwrap();

        for path in ["a [1].txt", "新文件.txt"] {
            append(&dir, path).unwrap();
        }
        let text = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert_eq!(text, "*.log\n/a \\[1\\].txt\n/新文件.txt\n");
        let status = crate::git::run(&dir, &["status", "--porcelain"]).unwrap();
        assert_eq!(String::from_utf8_lossy(&status).trim(), "?? .gitignore");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gitignore_是目录时不写() {
        let dir = std::env::temp_dir().join(format!("fr-ignore-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".gitignore")).unwrap();
        assert!(append(&dir, "x.txt").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn gitignore_是符号链接时不写() {
        let dir = std::env::temp_dir().join(format!("fr-ignore-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo")).unwrap();
        let repo = dir.join("repo");
        crate::git::run(&repo, &["init", "-q"]).unwrap();
        std::fs::write(dir.join("outside"), "keep\n").unwrap();
        std::os::unix::fs::symlink("../outside", repo.join(".gitignore")).unwrap();
        assert!(append(&repo, "x.txt").is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("outside")).unwrap(),
            "keep\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
