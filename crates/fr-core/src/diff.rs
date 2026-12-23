//! `repo.diff` 的结果：补丁的原样字节放在载荷里，这里只给目录（[`index`]）：每个文件、每个块在载荷
//! 里的位置，文件头里读出的路径、状态、二进制。各前端按位置取，不用自己再找文件头。
//!
//! 前缀写死成 `a/`、`b/`（diff 参数里带 `--src-prefix=a/ --dst-prefix=b/`），`core.quotepath`
//! 关着：路径只在有引号、反斜杠、控制字符时才加引号（C 的写法）。

use serde::{Deserialize, Serialize};

/// 一个文件改了什么。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Added,
    #[default]
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// 类型变了（普通文件、符号链接、子模块之间）
    TypeChanged,
    /// 合并冲突的组合 diff（`diff --cc`）
    Unmerged,
}

impl Status {
    /// `--raw` 的状态字母。
    pub fn from_letter(letter: char) -> Status {
        match letter {
            'A' => Status::Added,
            'D' => Status::Deleted,
            'R' => Status::Renamed,
            'C' => Status::Copied,
            'T' => Status::TypeChanged,
            'U' => Status::Unmerged,
            _ => Status::Modified,
        }
    }

    pub fn letter(self) -> char {
        match self {
            Status::Added => 'A',
            Status::Deleted => 'D',
            Status::Renamed => 'R',
            Status::Copied => 'C',
            Status::TypeChanged => 'T',
            Status::Unmerged => 'U',
            Status::Modified => 'M',
        }
    }
}

/// 补丁里的一个文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// 改后的路径；删掉的是原来的
    pub path: String,
    /// 改名、复制前的路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: Status,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub submodule: bool,
    /// 增加、删除的行数
    pub added: u32,
    pub removed: u32,
    /// 这个文件从 `diff --git` 起在载荷里的位置
    pub start: u64,
    pub len: u64,
    pub hunks: Vec<Hunk>,
    /// 补丁太大，这个文件的内容没给（`start`、`len` 为 0）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub omitted: bool,
}

/// 一个块（`@@ … @@` 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// 从 `@@` 那一行起在载荷里的位置
    pub start: u64,
    pub len: u64,
}

/// 补丁的目录：按 `diff --git`（冲突的 `diff --cc`）切成文件，再按 `@@` 切成块。
pub fn index(patch: &[u8]) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    let mut offset = 0usize;
    // 当前文件：（它在 files 里的下标，还在读文件头）
    let mut in_header = false;
    for line in patch.split_inclusive(|&b| b == b'\n') {
        let start = offset;
        offset += line.len();
        let text = trim_eol(line);
        if text.starts_with(b"diff --git ")
            || text.starts_with(b"diff --cc ")
            || text.starts_with(b"diff --combined ")
        {
            files.push(File {
                start: start as u64,
                status: match text.starts_with(b"diff --git ") {
                    true => Status::Modified,
                    false => Status::Unmerged,
                },
                ..File::default()
            });
            in_header = true;
            if let Some((old, new)) = split_git_line(text) {
                let file = files.last_mut().unwrap();
                file.path = new;
                file.old_path = Some(old);
            }
            close_file(&mut files, offset);
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if text.starts_with(b"@@") {
            in_header = false;
            if let Some(hunk) = parse_hunk_header(text, start) {
                file.hunks.push(hunk);
            }
        } else if in_header {
            header_line(file, text);
        } else if let Some(&first) = text.first() {
            match first {
                b'+' => file.added += 1,
                b'-' => file.removed += 1,
                _ => {}
            }
            if text.starts_with(b"+Subproject commit ") || text.starts_with(b"-Subproject commit ")
            {
                file.submodule = true;
            }
        }
        if let Some(hunk) = file.hunks.last_mut() {
            hunk.len = offset as u64 - hunk.start;
        }
        file.len = offset as u64 - file.start;
    }
    for file in &mut files {
        // 不是改名、复制的：只留一个路径
        if !matches!(file.status, Status::Renamed | Status::Copied) {
            if file.status == Status::Deleted
                && let Some(old) = file.old_path.take()
            {
                file.path = old;
            }
            file.old_path = None;
        }
    }
    files
}

/// 新起一个文件时，记下它的结束位置（下一行起再往后长）。
fn close_file(files: &mut [File], offset: usize) {
    if let Some(file) = files.last_mut() {
        file.len = offset as u64 - file.start;
    }
}

/// 文件头里的一行：路径、状态、二进制。
fn header_line(file: &mut File, text: &[u8]) {
    let after = |prefix: &[u8]| text.strip_prefix(prefix).map(unquote);
    if text.starts_with(b"new file mode ") {
        file.status = Status::Added;
        if text.ends_with(b"160000") {
            file.submodule = true;
        }
    } else if text.starts_with(b"deleted file mode ") {
        file.status = Status::Deleted;
        if text.ends_with(b"160000") {
            file.submodule = true;
        }
    } else if let Some(old) = after(b"rename from ") {
        file.status = Status::Renamed;
        file.old_path = Some(old);
    } else if let Some(new) = after(b"rename to ") {
        file.path = new;
    } else if let Some(old) = after(b"copy from ") {
        file.status = Status::Copied;
        file.old_path = Some(old);
    } else if let Some(new) = after(b"copy to ") {
        file.path = new;
    } else if let Some(name) = text.strip_prefix(b"--- ") {
        if let Some(old) = side_path(name, b"a/") {
            file.old_path.get_or_insert(old);
        }
    } else if let Some(name) = text.strip_prefix(b"+++ ") {
        if let Some(new) = side_path(name, b"b/") {
            file.path = new;
        }
    } else if text.starts_with(b"Binary files ") || text.starts_with(b"GIT binary patch") {
        file.binary = true;
    } else if let Some(index) = text.strip_prefix(b"index ")
        && index.ends_with(b" 160000")
    {
        file.submodule = true;
    }
}

/// `--- a/路径`、`+++ b/路径` 里的路径；`/dev/null` 没有。有空格的路径 git 在后面加一个制表符。
fn side_path(name: &[u8], prefix: &[u8]) -> Option<String> {
    let name = name.strip_suffix(b"\t").unwrap_or(name);
    if name == b"/dev/null" {
        return None;
    }
    let name = unquote(name);
    name.strip_prefix(std::str::from_utf8(prefix).unwrap_or_default())
        .map(str::to_string)
}

/// `diff --git a/旧 b/新` 里的两个路径。两边一样时从中间分（路径里有空格也分得对）；带引号的按引号分。
/// 改名的以 `rename from/to` 为准，这里只是兜底（只有二进制、权限改动的文件头里没有别的路径）。
fn split_git_line(text: &[u8]) -> Option<(String, String)> {
    let rest = text.strip_prefix(b"diff --git ")?;
    if rest.first() == Some(&b'"') {
        // 引号连同闭引号一起切出来，后面隔一个空格是另一边（可能也带引号）
        let end = quoted_end(rest)?;
        let old = unquote(&rest[..=end]);
        let new = unquote(rest.get(end + 1..)?.strip_prefix(b" ")?);
        return Some((
            old.strip_prefix("a/")?.into(),
            new.strip_prefix("b/")?.into(),
        ));
    }
    if rest.last() == Some(&b'"') {
        let at = rest.iter().position(|&b| b == b'"')?;
        let old = String::from_utf8_lossy(rest.get(..at.checked_sub(1)?)?).to_string();
        let new = unquote(&rest[at..]);
        return Some((
            old.strip_prefix("a/")?.into(),
            new.strip_prefix("b/")?.into(),
        ));
    }
    // `a/P b/P`：长度是 2 * (|P| + 2) + 1
    if rest.len() % 2 == 1 {
        let half = (rest.len() - 1) / 2;
        let (old, new) = (&rest[..half], &rest[half + 1..]);
        if old.strip_prefix(b"a/") == new.strip_prefix(b"b/") && old.starts_with(b"a/") {
            let path = String::from_utf8_lossy(&old[2..]).to_string();
            return Some((path.clone(), path));
        }
    }
    // 两边不一样又没引号：按第一个 ` b/` 分
    let at = rest.windows(3).position(|w| w == b" b/")?;
    let old = String::from_utf8_lossy(rest[..at].strip_prefix(b"a/")?).to_string();
    let new = String::from_utf8_lossy(&rest[at + 3..]).to_string();
    Some((old, new))
}

/// 从开头的引号起，配对的那个引号的位置。
fn quoted_end(text: &[u8]) -> Option<usize> {
    let mut escaped = false;
    for (ix, &b) in text.iter().enumerate().skip(1) {
        match (escaped, b) {
            (true, _) => escaped = false,
            (false, b'\\') => escaped = true,
            (false, b'"') => return Some(ix),
            _ => {}
        }
    }
    None
}

/// 去掉 git 的 C 式引号（`"a\tb\303\251"`）；没引号的原样。
pub fn unquote(text: &[u8]) -> String {
    let Some(inner) = text.strip_prefix(b"\"").and_then(|t| t.strip_suffix(b"\"")) else {
        return String::from_utf8_lossy(text).to_string();
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'r') => out.push(b'\r'),
            Some(b'a') => out.push(0x07),
            Some(b'b') => out.push(0x08),
            Some(b'f') => out.push(0x0c),
            Some(b'v') => out.push(0x0b),
            Some(d @ b'0'..=b'7') => {
                let mut value = (d - b'0') as u32;
                for _ in 0..2 {
                    match bytes.peek() {
                        Some(&next @ b'0'..=b'7') => {
                            value = value * 8 + (next - b'0') as u32;
                            bytes.next();
                        }
                        _ => break,
                    }
                }
                out.push(value as u8);
            }
            Some(other) => out.push(other),
            None => out.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// `@@ -a,b +c,d @@ …`（组合 diff 是 `@@@ -a,b -c,d +e,f @@@`，取第一个旧的和新的）。
fn parse_hunk_header(text: &[u8], start: usize) -> Option<Hunk> {
    let text = String::from_utf8_lossy(text);
    let mut old = None;
    let mut new = None;
    for part in text.split(' ').skip(1) {
        if part.starts_with('@') {
            break;
        }
        let range = |spec: &str| -> Option<(u32, u32)> {
            let (from, count) = match spec.split_once(',') {
                Some((from, count)) => (from, count),
                None => (spec, "1"),
            };
            Some((from.parse().ok()?, count.parse().ok()?))
        };
        if let Some(spec) = part.strip_prefix('-') {
            old = old.or(range(spec));
        } else if let Some(spec) = part.strip_prefix('+') {
            new = range(spec);
        }
    }
    let ((old_start, old_count), (new_start, new_count)) = (old?, new?);
    Some(Hunk {
        old_start,
        old_count,
        new_start,
        new_count,
        start: start as u64,
        len: 0,
    })
}

fn trim_eol(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(patch: &[u8], start: u64, len: u64) -> &[u8] {
        &patch[start as usize..(start + len) as usize]
    }

    #[test]
    fn 切成文件和块_位置对得上() {
        let patch = b"diff --git a/x y.txt b/x y.txt\n\
index 1..2 100644\n\
--- a/x y.txt\t\n\
+++ b/x y.txt\t\n\
@@ -1,2 +1,2 @@ fn\n a\n-b\n+B\n\
@@ -9 +9 @@\n-c\n+C\n\
diff --git a/bin.dat b/bin.dat\n\
new file mode 100644\n\
index 0000000..bdc955b\n\
Binary files /dev/null and b/bin.dat differ\n\
diff --git a/z.txt b/w.txt\n\
similarity index 100%\n\
rename from z.txt\n\
rename to w.txt\n";
        let files = index(patch);
        assert_eq!(files.len(), 3);
        let x = &files[0];
        assert_eq!(
            (x.path.as_str(), x.old_path.as_deref(), x.status),
            ("x y.txt", None, Status::Modified)
        );
        assert_eq!((x.added, x.removed), (2, 2));
        assert_eq!(x.hunks.len(), 2);
        assert!(
            slice(patch, x.hunks[0].start, x.hunks[0].len).starts_with(b"@@ -1,2 +1,2 @@ fn\n")
        );
        assert!(slice(patch, x.hunks[0].start, x.hunks[0].len).ends_with(b"+B\n"));
        assert_eq!(
            (
                x.hunks[1].old_start,
                x.hunks[1].old_count,
                x.hunks[1].new_count
            ),
            (9, 1, 1)
        );
        assert!(slice(patch, x.start, x.len).starts_with(b"diff --git a/x y.txt"));
        assert!(slice(patch, x.start, x.len).ends_with(b"+C\n"));
        let bin = &files[1];
        assert_eq!(
            (bin.path.as_str(), bin.status, bin.binary),
            ("bin.dat", Status::Added, true)
        );
        let moved = &files[2];
        assert_eq!(
            (moved.path.as_str(), moved.old_path.as_deref(), moved.status),
            ("w.txt", Some("z.txt"), Status::Renamed)
        );
        assert_eq!(moved.start + moved.len, patch.len() as u64);
    }

    /// 只有权限、二进制改动的文件头里只有 `diff --git` 这一行有路径：带引号的也要分对。
    #[test]
    fn 只有文件头一行路径_带引号() {
        let patch = b"diff --git \"a/\\303\\251 x.txt\" \"b/\\303\\251 x.txt\"\n\
old mode 100644\n\
new mode 100755\n\
diff --git \"a/q\\\"1.bin\" b/q2.bin\n\
similarity index 100%\n\
diff --git a/r.bin \"b/\\303\\251.bin\"\n\
index 1..2 100644\n\
Binary files a/r.bin and \"b/\\303\\251.bin\" differ\n";
        let files = index(patch);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, "é x.txt");
        assert_eq!(files[0].status, Status::Modified);
        assert_eq!(files[1].path, "q2.bin");
        assert_eq!(files[2].path, "é.bin");
        assert!(files[2].binary);
    }

    #[test]
    fn 带引号的路径和删掉的文件() {
        let patch = b"diff --git \"a/t\\303\\251\\\"q.txt\" \"b/t\\303\\251\\\"q.txt\"\n\
deleted file mode 100644\n\
index 1..0\n\
--- \"a/t\\303\\251\\\"q.txt\"\n\
+++ /dev/null\n\
@@ -1 +0,0 @@\n-x\n";
        let files = index(patch);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "té\"q.txt");
        assert_eq!(files[0].status, Status::Deleted);
        assert_eq!(files[0].old_path, None);
        assert_eq!(files[0].removed, 1);
    }

    #[test]
    fn 子模块和冲突的组合_diff() {
        let patch = b"diff --git a/sub b/sub\n\
index 1111111..2222222 160000\n\
--- a/sub\n\
+++ b/sub\n\
@@ -1 +1 @@\n-Subproject commit 1111111\n+Subproject commit 2222222\n\
diff --cc c.txt\n\
index 1,2..0\n\
--- a/c.txt\n\
+++ b/c.txt\n\
@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< ours\n";
        let files = index(patch);
        assert!(files[0].submodule);
        assert_eq!(files[1].status, Status::Unmerged);
        assert_eq!(files[1].path, "c.txt");
        assert_eq!(
            (files[1].hunks[0].old_start, files[1].hunks[0].new_count),
            (1, 5)
        );
    }
}
