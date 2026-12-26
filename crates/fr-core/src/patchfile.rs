//! 补丁文件：认出是哪种、预检能不能应用、应用。
//!
//! 补丁在本机读，内容经标准输入交给主机上的 git，不要求先把文件传上去。两种：
//! - 差异补丁（`git diff` 的输出）：只有改动，用 `git apply`。
//! - 提交补丁（`git format-patch` 的输出，一封封邮件）：带作者、时间、说明，可以用 `git am` 原样
//!   变回提交，也可以只取里面的改动。
//!
//! 预检要按文件说清楚能不能应用，只能读 git 的报错。那些话跟着主机的语言变，所以预检时把语言固定成
//! 英文（[`english`]）；真正应用时不改语言。

use crate::i18n::tr;

/// 补丁太大就不读了：界面要逐个文件列出来，主机上的 git 也要整份读进内存。
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;

/// 补丁里的一个提交（提交补丁才有）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MailCommit {
    pub id: String,
    pub author: String,
    pub subject: String,
}

/// 认出提交补丁里的各个提交；一个都没有就是差异补丁。按 `From <40 位哈希> ` 开头的行分封。
pub fn mail_commits(bytes: &[u8]) -> Vec<MailCommit> {
    let text = String::from_utf8_lossy(bytes);
    let mut commits: Vec<MailCommit> = Vec::new();
    // 在信头里（`From ` 行之后、第一个空行之前）
    let mut in_head = false;
    let mut continuing = false;
    for line in text.lines() {
        if let Some(id) = mail_start(line) {
            commits.push(MailCommit {
                id: id.to_string(),
                author: String::new(),
                subject: String::new(),
            });
            in_head = true;
            continuing = false;
            continue;
        }
        let Some(commit) = commits.last_mut().filter(|_| in_head) else {
            continue;
        };
        if line.is_empty() {
            in_head = false;
        } else if let Some(rest) = line.strip_prefix("From: ") {
            commit.author = decode_words(rest.split('<').next().unwrap_or(rest).trim());
            continuing = false;
        } else if let Some(rest) = line.strip_prefix("Subject: ") {
            commit.subject = strip_patch_tag(&decode_words(rest.trim()));
            continuing = true;
        } else if continuing && line.starts_with(' ') {
            // 折成几行的标题：编码的两段之间的空白不算，别的各留一个空格
            let more = decode_words(line.trim());
            if !(line.trim_start().starts_with("=?") && commit.subject_was_encoded()) {
                commit.subject.push(' ');
            }
            commit.subject.push_str(&more);
        } else {
            continuing = false;
        }
    }
    commits
}

impl MailCommit {
    /// 标题里有非 ASCII 字符：多半是编码过的，折行处不补空格。
    fn subject_was_encoded(&self) -> bool {
        !self.subject.is_ascii()
    }
}

/// `From 0123…（40 位） Mon Sep 17 00:00:00 2001`
fn mail_start(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("From ")?;
    let (id, tail) = rest.split_once(' ')?;
    let hex = id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && tail.contains("00:00:00 2001")).then_some(id)
}

/// 去掉标题前面的 `[PATCH 1/2]`。
fn strip_patch_tag(subject: &str) -> String {
    let subject = subject.trim();
    match subject
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    {
        Some((tag, rest)) if tag.starts_with("PATCH") => rest.trim().to_string(),
        _ => subject.to_string(),
    }
}

/// 信头里的 `=?UTF-8?q?…?=`、`=?UTF-8?b?…?=` 解出来；别的原样。
fn decode_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut last_encoded = false;
    while let Some(start) = rest.find("=?") {
        let (before, after) = rest.split_at(start);
        let decoded = decode_word(after);
        // 两个编码段之间只有空白：不算
        if !(last_encoded && decoded.is_some() && before.trim().is_empty()) {
            out.push_str(before);
        }
        match decoded {
            Some((word, len)) => {
                out.push_str(&word);
                rest = &after[len..];
                last_encoded = true;
            }
            None => {
                out.push_str("=?");
                rest = &after[2..];
                last_encoded = false;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 解一个编码段，返回（内容，这一段占了多少字节）。只认 UTF-8。
fn decode_word(text: &str) -> Option<(String, usize)> {
    let body = text.strip_prefix("=?")?;
    let mut parts = body.splitn(3, '?');
    let charset = parts.next()?;
    let kind = parts.next()?;
    let tail = parts.next()?;
    let end = tail.find("?=")?;
    let data = &tail[..end];
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    let bytes = match kind {
        "q" | "Q" => {
            let mut bytes = Vec::new();
            let raw = data.as_bytes();
            let mut i = 0;
            while i < raw.len() {
                match raw[i] {
                    b'_' => bytes.push(b' '),
                    b'=' if i + 3 <= raw.len() => {
                        let hex = std::str::from_utf8(raw.get(i + 1..i + 3)?).ok()?;
                        bytes.push(u8::from_str_radix(hex, 16).ok()?);
                        i += 2;
                    }
                    other => bytes.push(other),
                }
                i += 1;
            }
            bytes
        }
        "b" | "B" => base64(data)?,
        _ => return None,
    };
    let len = 2 + charset.len() + 1 + kind.len() + 1 + end + 2;
    Some((String::from_utf8_lossy(&bytes).into_owned(), len))
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// 补丁里的一个文件。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PatchFile {
    pub path: String,
    /// 改名前的路径
    pub orig: Option<String>,
    /// 增、删的行数；二进制文件没有
    pub lines: Option<(u32, u32)>,
    /// 补丁要新建这个文件
    pub created: bool,
    /// 补丁要删掉这个文件
    pub deleted: bool,
}

/// 列出补丁改了哪些文件（不看能不能应用）：`git apply --numstat --summary -z`，补丁从标准输入给。
pub fn list_args() -> Vec<String> {
    ["apply", "--numstat", "--summary", "-z", "-"]
        .map(String::from)
        .to_vec()
}

/// 解析 [`list_args`] 的输出。前面是 `增\t删\t路径\0`（改名的是 `增\t删\t\0旧\0新\0`），后面是
/// ` create mode 100644 路径` 这样的几行。同一个文件出现几次（提交补丁里几个提交都改了它）的合成一条。
pub fn parse_list(out: &[u8]) -> Vec<PatchFile> {
    let mut files: Vec<PatchFile> = Vec::new();
    let mut add = |path: String, orig: Option<String>, lines: Option<(u32, u32)>| match files
        .iter_mut()
        .find(|file| file.path == path)
    {
        Some(file) => {
            file.lines = match (file.lines, lines) {
                (Some((a, d)), Some((a2, d2))) => Some((a + a2, d + d2)),
                _ => None,
            }
        }
        None => files.push(PatchFile {
            path,
            orig,
            lines,
            created: false,
            deleted: false,
        }),
    };
    let mut fields = out.split(|b| *b == 0).peekable();
    let mut summary: Vec<u8> = Vec::new();
    while let Some(field) = fields.next() {
        let text = String::from_utf8_lossy(field);
        // 摘要那几行前面可能粘着上一条的换行
        let record = text.trim_start_matches('\n');
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            summary.extend_from_slice(field);
            summary.push(b'\n');
            continue;
        };
        let count = |text: &str| text.parse::<u32>().ok();
        let numeric = |text: &str| text == "-" || count(text).is_some();
        if !numeric(added) || !numeric(deleted) {
            summary.extend_from_slice(field);
            summary.push(b'\n');
            continue;
        }
        let lines = count(added).zip(count(deleted));
        if path.is_empty() {
            let orig = fields
                .next()
                .map(|f| String::from_utf8_lossy(f).into_owned());
            let new = fields
                .next()
                .map(|f| String::from_utf8_lossy(f).into_owned());
            if let Some(new) = new {
                add(new, orig, lines);
            }
        } else {
            add(path.to_string(), None, lines);
        }
    }
    for line in String::from_utf8_lossy(&summary).lines() {
        let line = line.trim();
        // `numstat -z` 对改名只给新路径，原路径在摘要的 rename 行里
        if let Some((from, to)) = line.strip_prefix("rename ").and_then(rename_paths)
            && let Some(file) = files.iter_mut().find(|file| file.path == to)
            && file.orig.is_none()
        {
            file.orig = Some(from);
            continue;
        }
        let created = line.strip_prefix("create mode ");
        let deleted = line.strip_prefix("delete mode ");
        let Some(rest) = created.or(deleted) else {
            continue;
        };
        // `100644 路径`
        let Some((_, path)) = rest.split_once(' ') else {
            continue;
        };
        if let Some(file) = files.iter_mut().find(|file| file.path == path) {
            file.created |= created.is_some();
            file.deleted |= deleted.is_some();
        }
    }
    files
}

/// 列出补丁里的文件（[`parse_list`]），改名的原路径以补丁里 `rename from`、`rename to` 那两行为准
/// （C 式引号照 git 的规则解）：摘要里的 `旧 => 新` 只是给人看的，路径里本来就有 ` => `、花括号时
/// 拆不对，原路径漏了，撤销时会删掉新文件却放不回旧文件。
pub fn list(out: &[u8], patch: &[u8]) -> Vec<PatchFile> {
    let mut files = parse_list(out);
    for (old, new) in renames(patch) {
        if let Some(file) = files.iter_mut().find(|file| file.path == new) {
            file.orig = Some(old);
        }
    }
    files
}

/// 补丁里改名的文件：（原路径，新路径）。
pub fn renames(patch: &[u8]) -> Vec<(String, String)> {
    crate::diff::index(patch)
        .into_iter()
        .filter(|file| file.status == crate::diff::Status::Renamed)
        .filter_map(|file| Some((file.old_path?, file.path)))
        .collect()
}

/// 解 `rename ` 后面的 `旧 => 新 (87%)`；公共的目录前缀、后缀写成 `前缀{旧 => 新}后缀`。
fn rename_paths(rest: &str) -> Option<(String, String)> {
    let rest = rest.rsplit_once(" (").map_or(rest, |(path, _)| path);
    let join = |prefix: &str, mid: &str, suffix: &str| {
        let joined = format!("{prefix}{mid}{suffix}");
        // 一边为空时 git 写成 `a/{ => b}/c`，空的那边留下 `//`
        match mid.is_empty() {
            true => joined.replacen("//", "/", 1),
            false => joined,
        }
    };
    if let (Some(open), Some(close)) = (rest.find('{'), rest.rfind('}'))
        && open < close
    {
        let (from, to) = rest[open + 1..close].split_once(" => ")?;
        let (prefix, suffix) = (&rest[..open], &rest[close + 1..]);
        return Some((join(prefix, from, suffix), join(prefix, to, suffix)));
    }
    let (from, to) = rest.split_once(" => ")?;
    Some((from.to_string(), to.to_string()))
}

/// 一个文件预检的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// 可以直接应用
    Clean,
    /// 和现在的内容对不上；三方合并能应用，冲突留在文件里
    Mismatch,
    /// 要改的文件不存在
    Missing,
    /// 要新建的文件已经存在
    Exists,
    /// 别的原因应用不了
    Failed,
}

impl Fit {
    /// 三方合并也救不了。
    pub fn hard(self) -> bool {
        matches!(self, Fit::Missing | Fit::Failed)
    }
}

/// 预检：`git apply --check --verbose`，补丁从标准输入给，带着 [`english`] 跑。`three_way` 时带
/// `--3way`：对不上的文件改用三方合并，看还有没有应用不了的；`index` 是应用到工作区并暂存
/// （`--index`，工作区和暂存区不一致就应用不上）。
pub fn check_args(three_way: bool, index: bool) -> Vec<String> {
    let mut args: Vec<String> = ["apply", "--check", "--verbose"].map(String::from).to_vec();
    if three_way {
        args.push("--3way".into());
    } else if index {
        args.push("--index".into());
    }
    args.push("-".into());
    args
}

/// 预检时 git 的环境：语言固定成英文，报错才认得出（见模块说明）。
pub fn english() -> Vec<(String, String)> {
    ["LC_ALL", "LANGUAGE", "LANG"]
        .map(|key| (key.to_string(), "C".to_string()))
        .to_vec()
}

/// 解析 [`check_args`] 的输出（标准错误）：每个文件一段，`Checking patch 路径...` 开头，后面是它的
/// 报错。返回（路径，结果）；改名的按新路径记。`known` 是补丁里的文件（[`list`]）：普通路径里本来就
/// 有 ` => ` 时按它认，不当成改名拆开。
pub fn parse_check(stderr: &[u8], known: &[String]) -> Vec<(String, Fit)> {
    let text = String::from_utf8_lossy(stderr);
    let mut out: Vec<(String, Fit)> = Vec::new();
    // 正在看哪个文件的报错
    let mut current: Option<usize> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Checking patch ") {
            let name = rest.strip_suffix("...").unwrap_or(rest);
            let path = checked_name(name, known);
            // 同一个文件检查几次（提交补丁里几个提交都改了它）：合成一条，已经记了不好的就留着
            current = Some(match out.iter().position(|(seen, _)| *seen == path) {
                Some(at) => at,
                None => {
                    out.push((path, Fit::Clean));
                    out.len() - 1
                }
            });
            continue;
        }
        let Some((_, fit)) = current.and_then(|at| out.get_mut(at)) else {
            continue;
        };
        let worse = if line.contains("with conflicts") {
            Some(Fit::Mismatch)
        } else if !line.starts_with("error:") {
            None
        } else if line.contains("No such file or directory")
            || line.contains("does not exist in index")
        {
            Some(Fit::Missing)
        } else if line.contains("already exists in") {
            Some(Fit::Exists)
        } else if line.contains("patch does not apply") || line.contains("patch failed") {
            Some(Fit::Mismatch)
        } else if line.contains("does not match index") {
            // 工作区和暂存区不一致（`--index`、`--3way` 才查）：三方合并也救不了，要先暂存或贮藏
            Some(Fit::Failed)
        } else if line.starts_with("error: while searching for") {
            None
        } else {
            Some(Fit::Failed)
        };
        if let Some(worse) = worse {
            // 一个文件报几句：留最要紧的那句（不存在、失败压过对不上）
            let rank = |fit: Fit| match fit {
                Fit::Clean => 0,
                Fit::Mismatch => 1,
                Fit::Exists => 2,
                Fit::Missing => 3,
                Fit::Failed => 4,
            };
            if rank(worse) > rank(*fit) {
                *fit = worse;
            }
        }
    }
    out
}

/// `Checking patch` 后面的名字：认得的整个就是；改名是 `旧 => 新`（两边各自可能带引号），
/// 按每个 ` => ` 试，新路径认得的那个；都认不得按第一个分。
fn checked_name(name: &str, known: &[String]) -> String {
    let whole = unquote(name);
    if known.contains(&whole) {
        return whole;
    }
    let splits: Vec<usize> = name.match_indices(" => ").map(|(at, _)| at).collect();
    if let Some(new) = (splits.iter())
        .map(|&at| unquote(&name[at + 4..]))
        .find(|new| known.contains(new))
    {
        return new;
    }
    match splits.first() {
        Some(&at) => unquote(&name[at + 4..]),
        None => whole,
    }
}

/// 预检没过（`code` 不是 0）却没认出是哪个文件的问题（报错对不上文件、没跑到 `Checking patch`）：
/// 认不出的都算应用不了，不把漏掉的当成能直接应用。`files` 是补丁里的文件。
pub fn settle(fits: &mut Vec<(String, Fit)>, code: Option<i32>, files: &[String]) {
    if code == Some(0) {
        return;
    }
    if !fits.iter().any(|(_, fit)| *fit != Fit::Clean) {
        for (_, fit) in fits.iter_mut() {
            *fit = Fit::Failed;
        }
    }
    for file in files {
        if !fits.iter().any(|(path, _)| path == file) {
            fits.push((file.clone(), Fit::Failed));
        }
    }
}

/// git 用 C 的写法括起来的路径（带引号、反斜杠、控制字符的才这样）还原；没括的原样。
pub fn unquote(name: &str) -> String {
    let Some(inner) = name
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return name.to_string();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let raw = inner.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] != b'\\' || i + 1 >= raw.len() {
            bytes.push(raw[i]);
            i += 1;
            continue;
        }
        i += 1;
        match raw[i] {
            b'n' => bytes.push(b'\n'),
            b't' => bytes.push(b'\t'),
            b'r' => bytes.push(b'\r'),
            b'a' => bytes.push(7),
            b'b' => bytes.push(8),
            b'f' => bytes.push(12),
            b'v' => bytes.push(11),
            b'0'..=b'7' => {
                let mut value = 0u32;
                let mut used = 0;
                while used < 3 && i < raw.len() && (b'0'..=b'7').contains(&raw[i]) {
                    value = value * 8 + u32::from(raw[i] - b'0');
                    i += 1;
                    used += 1;
                }
                bytes.push(value as u8);
                continue;
            }
            other => bytes.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 把补丁的改动应用到工作区（`index` 时一并暂存）；`three_way` 时对不上的文件做三方合并，冲突
/// 留在文件里（那时暂存区里也会留下冲突的三份）。补丁从标准输入给。
pub fn apply_args(index: bool, three_way: bool) -> Vec<String> {
    let mut args = vec!["apply".to_string()];
    if three_way {
        args.push("--3way".into());
    } else if index {
        args.push("--index".into());
    }
    args.push("-".into());
    args
}

/// 把提交补丁原样变回提交（保留作者、时间、说明；标题开头的方括号只去掉 `[PATCH …]`）。失败时停在一半，
/// 用 [`am_abort_args`] 退回去。
pub fn am_args(three_way: bool) -> Vec<String> {
    let mut args = ["am", "--keep-cr", "--keep-non-patch"]
        .map(String::from)
        .to_vec();
    if three_way {
        args.push("--3way".into());
    }
    args.push("-".into());
    args
}

pub fn am_abort_args() -> Vec<String> {
    vec!["am".into(), "--abort".into()]
}

// ---------- 界面共用（电脑版 fr-git 的 `repo/patch_io.rs`、网页）----------

/// 未跟踪的文件最多一个个取这么多个；超了不导出（补丁缺文件会让人误以为都搬走了）
pub const UNTRACKED_MAX: usize = 200;

/// 另存时默认的文件名。
pub fn file_name(source: &crate::repo::PatchSource) -> String {
    use crate::repo::PatchSource as Source;
    let short = |id: &str| id.chars().take(8).collect::<String>();
    match source {
        Source::Unstaged { .. } => "unstaged.patch".into(),
        Source::Staged { .. } => "staged.patch".into(),
        Source::Commits { ids } => match ids.as_slice() {
            [one] => format!("{}.patch", short(one)),
            _ => format!("{}-commits.patch", ids.len()),
        },
        Source::Stash { id } => format!("stash-{}.patch", short(id)),
        Source::Range { .. } => "compare.patch".into(),
    }
}

/// 未跟踪的文件超过上限的个数（会漏掉的）；没超是 0。
pub fn untracked_over(source: &crate::repo::PatchSource) -> usize {
    match source {
        crate::repo::PatchSource::Unstaged { untracked, .. } => {
            untracked.len().saturating_sub(UNTRACKED_MAX)
        }
        _ => 0,
    }
}

/// 剪贴板经过换行转换时（补丁头的行也是 CRLF）才把 CRLF 还原成 LF；否则内容行里的 `\r` 是文件本身
/// 的，原样留着，不然 CRLF 文件的补丁应用不上、新文件悄悄变成 LF。
pub fn normalize_clipboard(text: &str) -> String {
    let converted = text.split('\n').any(|line| {
        (line.starts_with("diff --git ") || line.starts_with("@@ ")) && line.ends_with('\r')
    });
    match converted {
        true => text.replace("\r\n", "\n"),
        false => text.to_string(),
    }
}

/// 文件名像不像补丁（`.patch`、`.diff`）。
pub fn is_patch_name(name: &str) -> bool {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            let ext = ext.to_ascii_lowercase();
            ext == "patch" || ext == "diff"
        }
        _ => false,
    }
}

/// 一段文字像不像补丁：有 `diff --git`、提交补丁的头，或者老式的 `---`/`+++` 文件头。
pub fn looks_like_patch(text: &str) -> bool {
    let mut minus = false;
    for line in text.lines().take(400) {
        if line.starts_with("diff --git ") || line.starts_with("From ") && line.contains(" 2001") {
            return true;
        }
        if line.starts_with("--- ") {
            minus = true;
        } else if minus && line.starts_with("+++ ") {
            return true;
        } else {
            minus = false;
        }
    }
    false
}

/// 一种应用方式的预检结果。
#[derive(Debug, Clone, Default)]
pub struct Checked {
    pub fits: std::collections::HashMap<String, Fit>,
    /// 预检真的跑出了结果；没有（连接中断、命令起不来、输出认不出）就不能当成可应用
    pub ok: bool,
}

impl Checked {
    pub fn from(parsed: Vec<(String, Fit)>) -> Self {
        Self {
            ok: !parsed.is_empty(),
            fits: parsed.into_iter().collect(),
        }
    }

    /// 预检没提到的文件按能应用算（预检本身是出了结果的）。
    pub fn get(&self, path: &str) -> Fit {
        self.fits.get(path).copied().unwrap_or(Fit::Clean)
    }
}

/// 应用补丁对话框里勾的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// 应用到工作区并暂存
    pub index: bool,
    /// 带提交的补丁原样变回提交
    pub as_commits: bool,
    pub three_way: bool,
}

/// 三种应用方式的预检（`repo.patch.check`）。
#[derive(Debug, Clone, Default)]
pub struct Prechecks {
    pub plain: Checked,
    pub indexed: Checked,
    pub three: Checked,
}

impl Prechecks {
    pub fn from(check: &crate::repo::PatchCheck) -> Self {
        Self {
            plain: Checked::from(check.plain.clone()),
            indexed: Checked::from(check.indexed.clone()),
            three: Checked::from(check.three.clone()),
        }
    }

    /// 不勾三方合并时直接应用用的那份预检：应用并暂存的要带 `--index`。
    pub fn direct(&self, options: Options) -> &Checked {
        match !options.as_commits && options.index {
            true => &self.indexed,
            false => &self.plain,
        }
    }

    /// 按现在勾的选项，这个文件行不行；预检没跑出结果是 None（不能当成可应用）。
    pub fn fit(&self, options: Options, path: &str) -> Option<Fit> {
        let table = match options.three_way {
            true => &self.three,
            false => self.direct(options),
        };
        table.ok.then(|| table.get(path))
    }

    /// 不勾三方合并时有几个文件应用不上、其中几个三方合并也救不了。
    pub fn trouble(&self, options: Options, files: &[PatchFile]) -> (usize, usize) {
        let direct = self.direct(options);
        let stuck = |file: &&PatchFile| direct.ok && direct.get(&file.path) != Fit::Clean;
        let hard =
            |file: &&PatchFile| stuck(file) && self.three.ok && self.three.get(&file.path).hard();
        (
            files.iter().filter(stuck).count(),
            files.iter().filter(hard).count(),
        )
    }

    /// 预检出了结果以后，能不能点「应用」；不能时是为什么。`staged`：暂存区里现在有东西。
    pub fn blocked(&self, options: Options, files: &[PatchFile], staged: bool) -> Option<String> {
        let active = match options.three_way {
            true => &self.three,
            false => self.direct(options),
        };
        if !active.ok {
            return Some(tr("补丁预检失败，未应用。").into());
        }
        let (stuck, hard) = self.trouble(options, files);
        if hard > 0 {
            return Some(crate::tf!(
                "{hard} 个文件无法应用（三方合并也失败）。补丁不会部分应用。",
                hard
            ));
        }
        if options.as_commits && staged {
            return Some(tr("暂存区有改动。请提交、取消暂存或改选「仅应用改动」。").into());
        }
        if options.as_commits && stuck > 0 {
            return Some(tr("文件内容不匹配。请改选「仅应用改动」并勾选三方合并。").into());
        }
        if stuck > 0 && !options.three_way {
            return Some(crate::tf!(
                "{stuck} 个文件无法直接应用。补丁不会部分应用；请勾选三方合并。",
                stuck
            ));
        }
        None
    }
}

/// 预检结果的颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Ok,
    Warn,
    Bad,
}

/// 一个文件预检的结果写成字和颜色。
pub fn fit_label(file: &PatchFile, fit: Option<Fit>) -> (&'static str, Tone) {
    let Some(fit) = fit else {
        return (tr("未检查"), Tone::Warn);
    };
    match fit {
        Fit::Clean if file.created => (tr("新文件"), Tone::Ok),
        Fit::Clean if file.deleted => (tr("可应用（删除）"), Tone::Ok),
        Fit::Clean => (tr("可应用"), Tone::Ok),
        Fit::Mismatch => (tr("与当前内容不一致"), Tone::Warn),
        Fit::Exists => (tr("文件已存在"), Tone::Warn),
        Fit::Missing => (tr("文件不存在"), Tone::Bad),
        Fit::Failed => (tr("无法应用"), Tone::Bad),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 认出提交补丁里的提交() {
        let mbox = "From d4cb9a42b78a162fc57be8bb10847fa7c19f0270 Mon Sep 17 00:00:00 2001\n\
From: =?UTF-8?q?=E5=BC=A0=E4=BC=9F?= <t@example.com>\n\
Date: Thu, 26 Nov 2026 10:00:00 +0800\n\
Subject: [PATCH 1/2] =?UTF-8?q?work=201=EF=BC=9A=E6=94=B9=20a=E3=80=81b?=\n\
\x20=?UTF-8?q?=EF=BC=8C=E5=8A=A0=20new?=\n\
\n\
---\n a.txt | 2 +-\n\
From: not a header\n\
diff --git a/a.txt b/a.txt\n\
From 29b882c7494e2cca9dc284f3de8f6bda7f6e295a Mon Sep 17 00:00:00 2001\n\
From: Alice <a@example.com>\n\
Subject: [PATCH 2/2] plain subject that is long enough to be folded\n\
\x20onto a second line\n\
\n";
        let commits = mail_commits(mbox.as_bytes());
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].id, "d4cb9a42b78a162fc57be8bb10847fa7c19f0270");
        assert_eq!(commits[0].author, "张伟");
        assert_eq!(commits[0].subject, "work 1：改 a、b，加 new");
        assert_eq!(commits[1].author, "Alice");
        assert_eq!(
            commits[1].subject,
            "plain subject that is long enough to be folded onto a second line"
        );
        // 差异补丁里没有提交；正文里碰巧有 From 开头的行不算
        assert!(mail_commits(b"diff --git a/a b/a\n+From me to you\n").is_empty());
        assert!(mail_commits(b"From someone who is not a hash\n").is_empty());
    }

    #[test]
    fn 编码的信头() {
        assert_eq!(decode_words("=?UTF-8?b?5L2g5aW9?= <a@b>"), "你好 <a@b>");
        assert_eq!(decode_words("=?utf-8?Q?a_b=3Dc?="), "a b=c");
        assert_eq!(decode_words("plain =? not encoded"), "plain =? not encoded");
        assert_eq!(decode_words("=?GBK?q?x?="), "=?GBK?q?x?=");
    }

    #[test]
    fn 列出补丁里的文件() {
        let out = b"2\t2\ta.txt\x001\t0\tb.txt\x000\t1\tkeep.txt\x001\t0\tnew.txt\x00-\t-\timg.png\x003\t1\t\x00old name.rs\x00new name.rs\x002\t0\ta.txt\x00 delete mode 100644 keep.txt\n create mode 100644 new.txt\n";
        let files = parse_list(out);
        let names: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            names,
            [
                "a.txt",
                "b.txt",
                "keep.txt",
                "new.txt",
                "img.png",
                "new name.rs"
            ]
        );
        // a.txt 出现两次，行数加起来
        assert_eq!(files[0].lines, Some((4, 2)));
        assert!(files[2].deleted && !files[2].created);
        assert!(files[3].created);
        assert_eq!(files[4].lines, None);
        assert_eq!(files[5].orig.as_deref(), Some("old name.rs"));
        assert!(parse_list(b"").is_empty());
    }

    #[test]
    fn 预检的结果按文件分() {
        let plain = "Checking patch a.txt...\nerror: while searching for:\nl1\nl2\n\nerror: patch failed: a.txt:1\nerror: a.txt: patch does not apply\nChecking patch b.txt...\nerror: b.txt: No such file or directory\nChecking patch keep.txt...\nChecking patch new.txt...\nerror: new.txt: already exists in working directory\nChecking patch \"\\344\\270\\255 \\\"x\\\".txt\"...\nChecking patch old.rs => new.rs...\n";
        assert_eq!(
            parse_check(plain.as_bytes(), &[]),
            [
                ("a.txt".to_string(), Fit::Mismatch),
                ("b.txt".to_string(), Fit::Missing),
                ("keep.txt".to_string(), Fit::Clean),
                ("new.txt".to_string(), Fit::Exists),
                ("中 \"x\".txt".to_string(), Fit::Clean),
                ("new.rs".to_string(), Fit::Clean),
            ]
        );
        let three = "Checking patch a.txt...\nApplied patch to 'a.txt' with conflicts.\nChecking patch b.txt...\nerror: b.txt: does not exist in index\nChecking patch keep.txt...\nFalling back to direct application...\nChecking patch new.txt...\nPerforming three-way merge...\nApplied patch to 'new.txt' with conflicts.\n";
        let fits = parse_check(three.as_bytes(), &[]);
        assert_eq!(fits[0].1, Fit::Mismatch);
        assert_eq!(fits[1].1, Fit::Missing);
        assert_eq!(fits[2].1, Fit::Clean);
        assert_eq!(fits[3].1, Fit::Mismatch);
        assert!(Fit::Missing.hard() && !Fit::Mismatch.hard() && !Fit::Exists.hard());
    }

    #[test]
    fn 参数() {
        assert_eq!(apply_args(false, false), ["apply", "-"]);
        assert_eq!(apply_args(true, false), ["apply", "--index", "-"]);
        assert_eq!(apply_args(true, true), ["apply", "--3way", "-"]);
        assert_eq!(
            am_args(true),
            ["am", "--keep-cr", "--keep-non-patch", "--3way", "-"]
        );
        assert_eq!(check_args(true, false)[3], "--3way");
        assert_eq!(check_args(false, true)[3..], ["--index", "-"]);
    }

    /// 真的跑一遍：对得上的、对不上的、不存在的、已存在的各一个。
    #[test]
    fn 对着真仓库预检和应用() {
        let dir = std::env::temp_dir().join(format!("fr-patchfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        write("a.txt", "l1\nl2\nl3\n");
        write("b.txt", "x1\n");
        write("中文 名.txt", "k\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "work"]);
        write("a.txt", "l1\nl2 changed\nl3\n");
        write("b.txt", "x1\nx2\n");
        write("new.txt", "n\n");
        std::fs::remove_file(dir.join("中文 名.txt")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "改动：一"]);
        let diff = git(&["diff", "main", "work"]);
        let mbox = git(&["format-patch", "--stdout", "main..work"]);
        git(&["checkout", "-q", "main"]);

        let run = |args: Vec<String>, stdin: &[u8]| {
            let (running, _) =
                crate::exec::spawn_env(&dir, &args, Some(stdin.to_vec()), None, &english())
                    .unwrap();
            let (out, finished) = running.collect().unwrap();
            (out, finished)
        };
        // 列文件
        let (out, finished) = run(list_args(), &diff);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let files = parse_list(&out);
        let names: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.txt", "new.txt", "中文 名.txt"]);
        assert!(files[2].created && files[3].deleted);
        // 干净时都能应用
        let (_, finished) = run(check_args(false, false), &diff);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let fits = parse_check(finished.stderr.as_bytes(), &[]);
        assert_eq!(fits.len(), 4, "{}", finished.stderr);
        assert!(fits.iter().all(|(_, fit)| *fit == Fit::Clean));
        assert_eq!(fits[3].0, "中文 名.txt");
        // 提交补丁认得出提交，当差异预检也行
        let commits = mail_commits(&mbox);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "改动：一");
        let (_, finished) = run(check_args(false, false), &mbox);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);

        // 把 a 的同一行改了、b 删了、new 先建出来
        write("a.txt", "l1\nl2 mine\nl3\n");
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        write("new.txt", "mine\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "main 上的改动"]);
        let (_, finished) = run(check_args(false, false), &diff);
        assert_ne!(finished.code, Some(0));
        let fits = parse_check(finished.stderr.as_bytes(), &[]);
        let fit = |name: &str| fits.iter().find(|(path, _)| path == name).unwrap().1;
        assert_eq!(fit("a.txt"), Fit::Mismatch, "{}", finished.stderr);
        assert_eq!(fit("b.txt"), Fit::Missing);
        assert_eq!(fit("new.txt"), Fit::Exists);
        assert_eq!(fit("中文 名.txt"), Fit::Clean);
        // 三方合并：a、new 能带着冲突应用，b 不存在还是不行
        let (_, finished) = run(check_args(true, false), &diff);
        let fits = parse_check(finished.stderr.as_bytes(), &[]);
        let fit = |name: &str| fits.iter().find(|(path, _)| path == name).unwrap().1;
        assert_eq!(fit("a.txt"), Fit::Mismatch, "{}", finished.stderr);
        assert_eq!(fit("b.txt"), Fit::Missing);

        // 回到干净的时候：应用并暂存；提交补丁变回提交
        git(&["reset", "-q", "--hard", "HEAD~1"]);
        let (_, finished) = run(apply_args(true, false), &diff);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let status = String::from_utf8(git(&["status", "--porcelain"])).unwrap();
        assert!(
            status.contains("M  a.txt") && status.contains("A  new.txt"),
            "{status}"
        );
        git(&["reset", "-q", "--hard"]);
        let (_, finished) = run(am_args(false), &mbox);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let log = String::from_utf8(git(&["log", "-1", "--format=%s"])).unwrap();
        assert_eq!(log.trim(), "改动：一");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 改名的原路径从摘要里取() {
        assert_eq!(
            rename_paths("a.txt => b.txt (100%)"),
            Some(("a.txt".into(), "b.txt".into()))
        );
        assert_eq!(
            rename_paths("d 1/{sub/old.txt => new sub.txt} (77%)"),
            Some(("d 1/sub/old.txt".into(), "d 1/new sub.txt".into()))
        );
        assert_eq!(
            rename_paths("a/{ => b}/c.txt (100%)"),
            Some(("a/c.txt".into(), "a/b/c.txt".into()))
        );
        let out = b"0\t0\td 1/f2.txt\x001\t0\td 1/new sub.txt\x00 rename f2.txt => d 1/f2.txt (100%)\n rename d 1/{sub/old.txt => new sub.txt} (77%)\n";
        let files = parse_list(out);
        assert_eq!(files[0].orig.as_deref(), Some("f2.txt"));
        assert_eq!(files[1].orig.as_deref(), Some("d 1/sub/old.txt"));
    }

    /// 路径里本来就有 ` => `、花括号：原路径按补丁里的 `rename from` 取，不靠拆摘要。
    #[test]
    fn 改名的原路径按补丁里的记录取() {
        let patch = b"diff --git \"a/x {1 => 2}.txt\" \"b/y => z.txt\"\n\
similarity index 100%\n\
rename from x {1 => 2}.txt\n\
rename to y => z.txt\n";
        let out = b"0\t0\ty => z.txt\x00 rename x {1 => 2}.txt => y => z.txt (100%)\n";
        let files = list(out, patch);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "y => z.txt");
        assert_eq!(files[0].orig.as_deref(), Some("x {1 => 2}.txt"));
        assert_eq!(
            renames(b"diff --git \"a/\\303\\251\" b/e\nrename from \"\\303\\251\"\nrename to e\n"),
            [("é".to_string(), "e".to_string())]
        );
    }

    /// 普通路径里的 ` => ` 认得出；预检没过又认不出是哪个文件的，都算应用不了。
    #[test]
    fn 预检认路径_没过时不把漏掉的当能应用() {
        let known = vec!["a => b.txt".to_string(), "c.txt".to_string()];
        let text = "Checking patch a => b.txt...\nerror: a => b.txt: patch does not apply\nChecking patch old.txt => c.txt...\n";
        let fits = parse_check(text.as_bytes(), &known);
        assert_eq!(
            fits,
            [
                ("a => b.txt".to_string(), Fit::Mismatch),
                ("c.txt".to_string(), Fit::Clean)
            ]
        );
        // 没过、报错对不上文件：都算应用不了，没列出来的也补上
        let mut fits = parse_check(b"error: corrupt patch at line 3\n", &known);
        settle(&mut fits, Some(128), &known);
        assert_eq!(
            fits,
            [
                ("a => b.txt".to_string(), Fit::Failed),
                ("c.txt".to_string(), Fit::Failed)
            ]
        );
        // 过了：照原样
        let mut fits = vec![("c.txt".to_string(), Fit::Clean)];
        settle(&mut fits, Some(0), &known);
        assert_eq!(fits, [("c.txt".to_string(), Fit::Clean)]);
        // 没过、认出了一个：别的照原样，没跑到的补上算应用不了
        let mut fits = vec![("c.txt".to_string(), Fit::Mismatch)];
        settle(&mut fits, Some(1), &known);
        assert_eq!(fits[1], ("a => b.txt".to_string(), Fit::Failed));
        assert_eq!(fits[0].1, Fit::Mismatch);
    }

    /// 真的 git：改名补丁列出原路径，`--index` 预检认得出工作区和暂存区不一致。
    #[test]
    fn 对着真仓库列改名和按暂存区预检() {
        let dir = std::env::temp_dir().join(format!("fr-patchfile-rn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("d 1/sub")).unwrap();
        let git = |args: &[&str]| crate::git::run(&dir, args).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        write("d 1/sub/old.txt", "one\ntwo\nthree\nfour\n");
        write("top.txt", "x\ny\nz\n");
        write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "base"]);
        write("a.txt", "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n");
        git(&["mv", "d 1/sub/old.txt", "d 1/new sub.txt"]);
        git(&["mv", "top.txt", "moved.txt"]);
        write("d 1/new sub.txt", "one\ntwo\nthree\nfour\nfive\n");
        git(&["add", "-A"]);
        let diff = git(&["diff", "--cached", "-M"]);
        git(&["reset", "-q", "--hard", "HEAD"]);

        let run = |args: Vec<String>, stdin: &[u8]| {
            let (running, _) =
                crate::exec::spawn_env(&dir, &args, Some(stdin.to_vec()), None, &english())
                    .unwrap();
            running.collect().unwrap()
        };
        let (out, finished) = run(list_args(), &diff);
        assert_eq!(finished.code, Some(0), "{}", finished.stderr);
        let files = parse_list(&out);
        let orig = |path: &str| {
            files
                .iter()
                .find(|file| file.path == path)
                .and_then(|file| file.orig.clone())
        };
        assert_eq!(orig("d 1/new sub.txt").as_deref(), Some("d 1/sub/old.txt"));
        assert_eq!(orig("moved.txt").as_deref(), Some("top.txt"));

        // 工作区里改了远处的一行、没暂存：直接应用能行，`--index` 不行
        write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\nnine\n");
        let (_, plain) = run(check_args(false, false), &diff);
        assert_eq!(plain.code, Some(0), "{}", plain.stderr);
        let (_, indexed) = run(check_args(false, true), &diff);
        assert_ne!(indexed.code, Some(0), "{}", indexed.stderr);
        let fits = parse_check(indexed.stderr.as_bytes(), &[]);
        assert!(fits.iter().any(|(_, fit)| *fit != Fit::Clean), "{fits:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 工作区和暂存区不一致的算应用不了() {
        let known = vec!["story.txt".to_string()];
        let three = "Checking patch story.txt...\nerror: story.txt: does not match index\n";
        assert_eq!(
            parse_check(three.as_bytes(), &known),
            vec![("story.txt".to_string(), Fit::Failed)]
        );
    }

    #[test]
    fn 认出像补丁的文字() {
        assert!(looks_like_patch("diff --git a/x b/x\nindex 1..2\n"));
        assert!(looks_like_patch(
            "From 0123456789012345678901234567890123456789 Mon Sep 17 00:00:00 2001\nFrom: a\n"
        ));
        assert!(looks_like_patch("--- a/x\n+++ b/x\n@@ -1 +1 @@\n"));
        assert!(!looks_like_patch("hello\n--- not a patch\nworld\n"));
        assert!(!looks_like_patch(""));
    }

    #[test]
    fn 按扩展名认补丁文件() {
        assert!(is_patch_name("a.patch") && is_patch_name("B.DIFF"));
        assert!(is_patch_name("C:\\x\\y.patch") && is_patch_name("/x/y.diff"));
        assert!(!is_patch_name("a.txt") && !is_patch_name("patch") && !is_patch_name(".patch"));
    }

    #[test]
    fn 补丁的默认文件名() {
        use crate::repo::PatchSource as Source;
        let commits = Source::Commits {
            ids: vec!["abcdef0123".into(), "1234567890".into()],
        };
        assert_eq!(file_name(&commits), "2-commits.patch");
        let one = Source::Commits {
            ids: vec!["abcdef0123".into()],
        };
        assert_eq!(file_name(&one), "abcdef01.patch");
        let stash = Source::Stash {
            id: "abcdef0123".into(),
        };
        assert_eq!(file_name(&stash), "stash-abcdef01.patch");
    }

    #[test]
    fn 剪贴板的换行只在整体被转换时还原() {
        // 补丁头也是 CRLF：剪贴板转换过
        let converted = "diff --git a/x b/x\r\n@@ -1 +1 @@\r\n-a\r\n+b\r\n";
        assert_eq!(
            normalize_clipboard(converted),
            "diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b\n"
        );
        // 头是 LF、内容行带 CR：文件本身是 CRLF，原样留着
        let crlf_file = "diff --git a/x b/x\n@@ -1 +1 @@\n-a\r\n+b\r\n";
        assert_eq!(normalize_clipboard(crlf_file), crlf_file);
    }

    #[test]
    fn 未跟踪文件超限不静默漏掉() {
        let many = |n: usize| crate::repo::PatchSource::Unstaged {
            paths: Vec::new(),
            untracked: (0..n).map(|i| format!("f{i}")).collect(),
        };
        assert_eq!(untracked_over(&many(UNTRACKED_MAX)), 0);
        assert_eq!(untracked_over(&many(UNTRACKED_MAX + 3)), 3);
    }

    #[test]
    fn 预检_对不上的要勾三方合并_救不了的不让应用() {
        let file = |path: &str| PatchFile {
            path: path.into(),
            orig: None,
            lines: Some((1, 1)),
            created: false,
            deleted: false,
        };
        let files = vec![file("a"), file("b")];
        let checks = Prechecks {
            plain: Checked::from(vec![("a".into(), Fit::Clean), ("b".into(), Fit::Mismatch)]),
            indexed: Checked::default(),
            three: Checked::from(vec![("a".into(), Fit::Clean), ("b".into(), Fit::Clean)]),
        };
        let mut options = Options::default();
        assert_eq!(checks.trouble(options, &files), (1, 0));
        assert!(
            checks
                .blocked(options, &files, false)
                .unwrap()
                .contains('1')
        );
        options.three_way = true;
        assert_eq!(checks.blocked(options, &files, false), None);
        assert_eq!(fit_label(&files[1], checks.fit(options, "b")).1, Tone::Ok);
        // 应用并暂存的预检没跑出结果：不当成可应用
        options = Options {
            index: true,
            ..Options::default()
        };
        assert_eq!(checks.fit(options, "a"), None);
        assert!(checks.blocked(options, &files, false).is_some());
        // 作为提交应用时暂存区有东西不行
        options = Options {
            as_commits: true,
            three_way: false,
            index: false,
        };
        let clean = Prechecks {
            plain: Checked::from(vec![("a".into(), Fit::Clean)]),
            ..Prechecks::default()
        };
        assert!(clean.blocked(options, &files[..1], true).is_some());
        assert_eq!(clean.blocked(options, &files[..1], false), None);
    }
}
