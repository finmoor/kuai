//! 文件页的几样纯计算，电脑版和网页端共用：文件内容的编码和换行（解成能编辑的文字、照原样写回去）、
//! 按扩展名分哪些在编辑器里打开、名字合不合规矩、过滤框里的字对不对得上一个路径。

use crate::i18n::tr;
use crate::tf;

/// 这么大以内的文件在编辑器里打开
pub const TEXT_LIMIT: u64 = 2 << 20;
/// 这么大以内的图片直接显示
pub const IMAGE_LIMIT: u64 = 20 << 20;
/// 过滤时最多列这么多个文件
pub const MATCH_MAX: usize = 300;
/// 开头这么多字节里有 NUL 就当成二进制
const SNIFF: usize = 8000;

/// 文件的编码。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    Gb18030,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Gb18030 => "GB18030",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        }
    }
}

/// 解出来的文字，和写回去要用的那几样。
#[derive(Debug, PartialEq)]
pub struct Decoded {
    /// 换行统一成 `\n`
    pub text: String,
    pub encoding: Encoding,
    /// 开头有 BOM（写回去时照样带上）
    pub bom: bool,
    /// 换行是 CRLF（两种混着的按多的算）
    pub crlf: bool,
    /// 不能编辑的原因：写回去得不到原来的字节
    pub readonly: Option<&'static str>,
}

/// 把文件内容变成能编辑的文字；`None` 是二进制文件。
pub fn decode(bytes: &[u8]) -> Option<Decoded> {
    let (encoding, body, bom) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (Encoding::Utf8, rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (Encoding::Utf16Le, rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (Encoding::Utf16Be, rest, true)
    } else {
        (Encoding::Utf8, bytes, false)
    };
    let mut readonly = None;
    let (text, encoding) = match encoding {
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let decoder = match encoding {
                Encoding::Utf16Le => encoding_rs::UTF_16LE,
                _ => encoding_rs::UTF_16BE,
            };
            let (text, _) = decoder.decode_without_bom_handling(body);
            // 编码库写不出 UTF-16
            readonly = Some(tr("UTF-16 文件只读。"));
            (text.into_owned(), encoding)
        }
        _ => {
            if body[..body.len().min(SNIFF)].contains(&0) {
                return None;
            }
            match std::str::from_utf8(body) {
                Ok(text) => (text.to_string(), Encoding::Utf8),
                Err(_) => {
                    let (text, _, bad) = encoding_rs::GB18030.decode(body);
                    // 解出来再编回去和原来一样才让改：不然没动过的地方也会被写坏
                    let (back, _, lossy) = encoding_rs::GB18030.encode(&text);
                    if bad || lossy || back.as_ref() != body {
                        readonly = Some(tr("无法识别文件编码，文件只读。"));
                    }
                    (text.into_owned(), Encoding::Gb18030)
                }
            }
        }
    };
    let crlf_count = text.matches("\r\n").count();
    let crlf = crlf_count > 0 && crlf_count * 2 >= text.matches('\n').count();
    Some(Decoded {
        text: if crlf_count > 0 {
            text.replace("\r\n", "\n")
        } else {
            text
        },
        encoding,
        bom,
        crlf,
        readonly,
    })
}

/// 把编辑器里的文字变回要写进文件的字节。读进来时换行已经统一成 `\n`，但粘贴进来的文字（Windows
/// 剪贴板里一般是 `\r\n`）编辑器不改：先统一成 `\n`，不然 CRLF 文件里会写出 `\r\r\n`、LF 文件里
/// 混进 `\r\n`。
pub fn encode(text: &str, encoding: Encoding, bom: bool, crlf: bool) -> Vec<u8> {
    let text = match (crlf, text.contains("\r\n")) {
        (true, _) => std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\n', "\r\n")),
        (false, true) => std::borrow::Cow::Owned(text.replace("\r\n", "\n")),
        (false, false) => std::borrow::Cow::Borrowed(text),
    };
    let mut bytes = Vec::with_capacity(text.len() + 3);
    match encoding {
        Encoding::Gb18030 => bytes.extend_from_slice(&encoding_rs::GB18030.encode(&text).0),
        // UTF-16 的文件是只读的，走不到这里；真走到了按 UTF-8 写
        _ => {
            if bom {
                bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            bytes.extend_from_slice(text.as_bytes());
        }
    }
    bytes
}

/// 能直接显示的图片格式。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Svg,
    Bmp,
    Ico,
}

impl ImageKind {
    /// 浏览器认的类型名。
    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Png => "image/png",
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Gif => "image/gif",
            ImageKind::Webp => "image/webp",
            ImageKind::Svg => "image/svg+xml",
            ImageKind::Bmp => "image/bmp",
            ImageKind::Ico => "image/x-icon",
        }
    }
}

/// 按扩展名分：在编辑器里打开、当图片显示，还是不在这里显示。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Text,
    Image(ImageKind),
    /// 不在这里显示的文件，带着它是哪一类（「PDF 文档」「视频」……）
    Opaque(&'static str),
}

/// 扩展名（小写，不带点）；`.gitignore` 这种只有点开头的没有扩展名。
pub fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

pub fn classify(path: &str) -> Class {
    match extension(path).as_str() {
        "png" => Class::Image(ImageKind::Png),
        "jpg" | "jpeg" => Class::Image(ImageKind::Jpeg),
        "gif" => Class::Image(ImageKind::Gif),
        "webp" => Class::Image(ImageKind::Webp),
        "svg" => Class::Image(ImageKind::Svg),
        "bmp" => Class::Image(ImageKind::Bmp),
        "ico" => Class::Image(ImageKind::Ico),
        "pdf" => Class::Opaque(tr("PDF 文档")),
        "doc" | "docx" | "rtf" | "odt" | "wps" => Class::Opaque(tr("Word 文档")),
        "xls" | "xlsx" | "xlsm" | "ods" | "et" => Class::Opaque(tr("Excel 表格")),
        "ppt" | "pptx" | "odp" | "dps" => Class::Opaque(tr("PowerPoint 演示文稿")),
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "flv" | "wmv" | "m4v" | "ts" if is_video(path) => {
            Class::Opaque(tr("视频"))
        }
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" => {
            Class::Opaque(tr("音频"))
        }
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "jar" | "war"
        | "whl" | "deb" | "rpm" | "apk" | "iso" | "dmg" => Class::Opaque(tr("压缩包")),
        "ttf" | "otf" | "woff" | "woff2" | "eot" => Class::Opaque(tr("字体")),
        "tif" | "tiff" | "psd" | "ai" | "heic" | "avif" | "raw" | "sketch" | "fig" => {
            Class::Opaque(tr("图片"))
        }
        "exe" | "dll" | "so" | "dylib" | "bin" | "o" | "a" | "lib" | "obj" | "class" | "pyc"
        | "wasm" | "db" | "sqlite" | "sqlite3" | "pdb" | "rlib" | "rmeta" => {
            Class::Opaque(tr("二进制文件"))
        }
        _ => Class::Text,
    }
}

/// 照名字是不是 PDF：各端自己画，不当成不显示的（[`classify`] 照旧归在不显示的里，画不了的端用它）。
pub fn is_pdf(path: &str) -> bool {
    extension(path) == "pdf"
}

/// 照内容是不是 PDF：开头一段（1 KB）里有 `%PDF-`，规范允许它前面有别的。读到开头就能认，不用整个读完。
pub fn looks_pdf(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(5).any(|part| part == b"%PDF-")
}

/// 照内容是不是 SVG：前面可以有 XML 声明、注释。
pub fn looks_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<svg")
        || ((head.starts_with("<?xml") || head.starts_with("<!")) && head.contains("<svg"))
}

/// 语法高亮用的语言名（组件库认的），和状态栏里显示的名字。
pub fn language(path: &str) -> (&'static str, &'static str) {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    match name.as_str() {
        "makefile" | "gnumakefile" => return ("make", "Makefile"),
        "dockerfile" => return ("bash", "Dockerfile"),
        "cmakelists.txt" => return ("cmake", "CMake"),
        "cargo.lock" => return ("toml", "TOML"),
        ".gitignore" | ".gitattributes" | ".dockerignore" | ".editorconfig" | ".env" => {
            return ("bash", tr("配置"));
        }
        _ => {}
    }
    match extension(path).as_str() {
        "rs" => ("rust", "Rust"),
        "go" => ("go", "Go"),
        "py" | "pyi" => ("python", "Python"),
        "js" | "mjs" | "cjs" | "jsx" => ("javascript", "JavaScript"),
        "ts" | "mts" | "cts" => ("typescript", "TypeScript"),
        "tsx" => ("tsx", "TSX"),
        "json" | "jsonc" | "json5" | "map" => ("json", "JSON"),
        "toml" => ("toml", "TOML"),
        "yaml" | "yml" => ("yaml", "YAML"),
        "md" | "mdx" | "markdown" => ("markdown", "Markdown"),
        "html" | "htm" | "xml" | "vue" | "xaml" | "plist" => ("html", "HTML"),
        "svelte" => ("svelte", "Svelte"),
        "astro" => ("astro", "Astro"),
        "css" | "scss" | "less" => ("css", "CSS"),
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "conf" | "ini" | "cfg"
        | "properties" => ("bash", "Shell"),
        "c" | "h" => ("c", "C"),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ino" => ("cpp", "C++"),
        "cs" => ("csharp", "C#"),
        "java" => ("java", "Java"),
        "kt" | "kts" => ("kotlin", "Kotlin"),
        "swift" => ("swift", "Swift"),
        "scala" | "sc" => ("scala", "Scala"),
        "rb" | "gemspec" | "rake" => ("ruby", "Ruby"),
        "php" => ("php", "PHP"),
        "lua" => ("lua", "Lua"),
        "zig" => ("zig", "Zig"),
        "ex" | "exs" => ("elixir", "Elixir"),
        "sql" => ("sql", "SQL"),
        "proto" => ("proto", "Protobuf"),
        "graphql" | "gql" => ("graphql", "GraphQL"),
        "cmake" => ("cmake", "CMake"),
        "mk" => ("make", "Makefile"),
        "diff" | "patch" => ("diff", "Diff"),
        "erb" => ("erb", "ERB"),
        "ejs" => ("ejs", "EJS"),
        _ => ("text", tr("纯文本")),
    }
}

/// 文件名前面的图标（电脑版、网页的文件树共用）：图片、文档、表格、演示、视频、音频、压缩包、字体、
/// 二进制；文本按语言分文档、配置、脚本、代码。各端把名字对到自己的图标上。
pub fn file_icon(path: &str) -> &'static str {
    match classify(path) {
        Class::Image(_) => return "image",
        Class::Opaque(_) => {
            return match extension(path).as_str() {
                "pdf" | "doc" | "docx" | "rtf" | "odt" | "wps" => "text",
                "xls" | "xlsx" | "xlsm" | "ods" | "et" => "sheet",
                "ppt" | "pptx" | "odp" | "dps" => "slides",
                "mp4" | "mov" | "mkv" | "avi" | "webm" | "flv" | "wmv" | "m4v" => "video",
                "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" => "audio",
                "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" => "archive",
                "ttf" | "otf" | "woff" | "woff2" | "eot" => "font",
                "tif" | "tiff" | "psd" | "ai" | "heic" | "avif" | "raw" => "image",
                _ => "binary",
            };
        }
        Class::Text => {}
    }
    match language(path).0 {
        "markdown" | "text" => "text",
        "json" | "toml" | "yaml" => "braces",
        "bash" | "make" | "cmake" => "script",
        _ => "code",
    }
}

/// `.ts` 多半是 TypeScript，不是视频；别的视频扩展名没有歧义。
fn is_video(path: &str) -> bool {
    extension(path) != "ts"
}

/// 文件名、目录名里不能有的字符（Windows 上建不出来，传到本机也会出问题）。
const BAD_CHARS: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// 名字合不合规矩；不合时返回给用户看的说明。`nested` 为真时可以用 `/` 带上目录。
pub fn name_error(name: &str, nested: bool) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some(tr("请填写名称").into());
    }
    if !nested && name.contains('/') {
        return Some(tr("名称中不能包含 /").into());
    }
    if let Some(bad) = name
        .chars()
        .find(|c| BAD_CHARS.contains(c) || c.is_control())
    {
        return Some(tf!("名称中不能包含 {bad}", bad));
    }
    for part in name.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Some(tr("名称无效").into());
        }
        if part.ends_with(' ') || part.ends_with('.') || part.starts_with(' ') {
            return Some(tr("名称的首尾不能是空格，末尾不能是句点").into());
        }
        if crate::files::is_git_name(part) {
            return Some(tr("不能使用 Git 保留名称 .git").into());
        }
    }
    None
}

/// 拆成所在的目录和名字。
pub fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// 过滤框里的字拆成几段（小写；反斜杠当斜杠）：整段的字，和按斜杠、空格拆开的各段。
pub fn needle_parts(typed: &str) -> (String, Vec<String>) {
    let needle = typed.replace('\\', "/").to_lowercase();
    let parts = needle
        .split(|c: char| c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    (needle, parts)
}

/// 过滤框里的字对得上这个路径（小写）时是第几档：0 名字里有整段字，1 路径里有整段字，2 按斜杠、
/// 空格拆开的几段依次出现在路径里（`docs/design/reliab` 对得上
/// `docs/design/reliability/design-demos/reliability.html`，中间的目录可以不写）。对不上是 None。
pub fn match_rank<S: AsRef<str>>(path: &str, needle: &str, parts: &[S]) -> Option<u8> {
    let name = split(path).1;
    if name.contains(needle) {
        return Some(0);
    }
    if path.contains(needle) {
        return Some(1);
    }
    let mut from = 0;
    for part in parts {
        let part = part.as_ref();
        let at = path[from..].find(part)?;
        from += at + part.len();
    }
    (!parts.is_empty()).then_some(2)
}

/// 照过滤框里的字从文件清单里筛：按 [`match_rank`] 的档排，最多 [`MATCH_MAX`] 个。
pub fn filter_paths<'a>(files: impl IntoIterator<Item = &'a str>, typed: &str) -> Vec<&'a str> {
    let (needle, parts) = needle_parts(typed);
    let mut ranked: [Vec<&str>; 3] = Default::default();
    for path in files {
        let Some(rank) = match_rank(&path.to_lowercase(), &needle, &parts) else {
            continue;
        };
        ranked[rank as usize].push(path);
        if ranked[0].len() >= MATCH_MAX {
            break;
        }
    }
    let mut rows: Vec<&str> = ranked.into_iter().flatten().collect();
    rows.truncate(MATCH_MAX);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 是不是_pdf() {
        assert!(is_pdf("a/说明.PDF") && !is_pdf("pdf") && !is_pdf("a.pdf.txt"));
        assert!(looks_pdf(b"%PDF-1.7\n") && looks_pdf(b"\n\n%PDF-2.0"));
        let late = [&[b' '; 2000][..], b"%PDF-1.7"].concat();
        assert!(!looks_pdf(&late) && !looks_pdf(b"%PDF") && !looks_pdf(b""));
        // 不在这里显示的那几类里还是有它
        assert!(matches!(classify("a.pdf"), Class::Opaque(_)));
    }

    #[test]
    fn 过滤_名字里有的在前_中间的目录可以不写() {
        let files = [
            "docs/design/reliability/design-demos/reliability.html",
            "src/card/index.ts",
            "src/components/Card.tsx",
            "README.md",
        ];
        assert_eq!(
            filter_paths(files, "card"),
            ["src/components/Card.tsx", "src/card/index.ts"]
        );
        assert_eq!(
            filter_paths(files, "docs\\design reliab"),
            ["docs/design/reliability/design-demos/reliability.html"]
        );
        assert!(filter_paths(files, "nope").is_empty());
    }
}
