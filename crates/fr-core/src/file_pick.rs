//! Git 页「选择文件」：跟踪着的文件加上各级目录，按输入的字筛选（电脑版、网页共用）。

/// 最多显示多少行；再多就让用户多输几个字
pub const MAX_ROWS: usize = 200;

/// 跟踪着的文件（`repo.files`）加上各级目录。
pub fn with_dirs(list: Vec<String>) -> Vec<String> {
    let mut files = list;
    // 有冲突的文件在暂存区里有两三个版本，git ls-files 每个版本各列一行（相邻）
    files.dedup();
    // 目录也能选（看目录历史）：各级目录排在文件后面，以 `/` 结尾。没输入字时先看到的还是文件
    let mut dirs: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in &files {
        let mut end = 0;
        while let Some(at) = file[end..].find('/') {
            end += at + 1;
            if seen.insert(&file[..end]) {
                dirs.push(file[..end].to_string());
            }
        }
    }
    dirs.sort();
    drop(seen);
    files.extend(dirs);
    files
}

/// 按输入的字（小写、去掉两头空白）筛选，不分大小写：文件名（目录是它自己的名字）里有的排在前面，
/// 其次是路径里有的。返回最多 [`MAX_ROWS`] 个和匹配的总数。
pub fn filter<S: AsRef<str> + Clone>(files: &[S], needle: &str) -> (Vec<S>, usize) {
    if needle.is_empty() {
        return (files.iter().take(MAX_ROWS).cloned().collect(), files.len());
    }
    let (mut by_name, mut by_path) = (Vec::new(), Vec::new());
    let mut total = 0;
    for file in files {
        let lower = file.as_ref().to_lowercase();
        if !lower.contains(needle) {
            continue;
        }
        total += 1;
        let name = lower
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(&lower);
        if name.contains(needle) {
            if by_name.len() < MAX_ROWS {
                by_name.push(file.clone());
            }
        } else if by_path.len() < MAX_ROWS {
            by_path.push(file.clone());
        }
    }
    by_name.extend(by_path);
    by_name.truncate(MAX_ROWS);
    (by_name, total)
}

#[cfg(test)]
mod tests {
    use super::{MAX_ROWS, filter, with_dirs};

    /// `git ls-files -z` 那样 NUL 隔开的路径
    fn parse_files(bytes: &[u8]) -> Vec<String> {
        with_dirs(
            (bytes.split(|b| *b == 0))
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect(),
        )
    }

    fn files(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn 拆出文件列表() {
        let got = parse_files(b"a.txt\0src/b.rs\0");
        assert_eq!(got, files(&["a.txt", "src/b.rs", "src/"]));
    }

    #[test]
    fn 各级目录各列一次_排在文件后面() {
        let got = parse_files(b"src/login/a.ts\0src/login/b.ts\0src/c.ts\0docs/d.md\0");
        assert_eq!(
            got,
            files(&[
                "src/login/a.ts",
                "src/login/b.ts",
                "src/c.ts",
                "docs/d.md",
                "docs/",
                "src/",
                "src/login/",
            ])
        );
    }

    #[test]
    fn 目录按自己的名字算() {
        let all = parse_files(b"src/login/api.ts\0src/login/form.ts\0src/relogin.ts\0");
        let (got, total) = filter(&all, "login");
        assert_eq!(total, 4);
        // 名字里有的在前（文件、目录），只是路径里有的在后
        assert_eq!(
            got,
            files(&[
                "src/relogin.ts",
                "src/login/",
                "src/login/api.ts",
                "src/login/form.ts",
            ])
        );
    }

    #[test]
    fn 有冲突的文件只列一次() {
        let got = parse_files(b"a.txt\0a.txt\0a.txt\0b.txt\0");
        assert_eq!(got, files(&["a.txt", "b.txt"]));
    }

    #[test]
    fn 文件名里有的排在前面() {
        let all = files(&["main/readme.md", "src/main.rs", "docs/other.md"]);
        let (got, total) = filter(&all, "main");
        assert_eq!(total, 2);
        assert_eq!(got, files(&["src/main.rs", "main/readme.md"]));
    }

    #[test]
    fn 不输字时列出全部并报总数() {
        let all: Vec<String> = (0..MAX_ROWS + 5).map(|i| format!("f{i}")).collect();
        let (got, total) = filter(&all, "");
        assert_eq!((got.len(), total), (MAX_ROWS, MAX_ROWS + 5));
    }
}
