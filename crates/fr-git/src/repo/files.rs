//! 文件页：左边是仓库目录的树，右边是打开的文件（编辑器、图片预览，或者一张「此类文件不在这里显示」的卡片）。
//!
//! 定位是「看和小改」：打开、改几行、保存，新建、改名、删除、上传、下载。不做补全、跳转、调试，
//! 要这些就在 VS Code 里打开。
//!
//! 读写都经 [`Channel`] 的 `fs_*`：本机仓库直接读写磁盘，服务器上的仓库交给 kuaid，路径都相对仓库根。
//!
//! - 树一层层按需列（[`RepoView::list_dir`]），被 .gitignore 忽略的（`target/` 这些）变淡，
//!   改过的、没跟踪的文件标 M、U，里面有改动的目录带一个点。过滤框里有字时不显示树，
//!   按路径列出匹配的文件。
//! - 单击是预览（标签上的名字是斜体，再点别的文件就换掉），双击或者动手改了才留下。
//! - 保存时带着打开时的修改时间和大小：磁盘上的已经不是那样了就不写，在编辑区上面提示。
//! - 仓库有变化（文件监听）时重列展开着的目录，再看一遍打开的文件：没有没保存的修改就直接
//!   重新载入，有就提示冲突。
//! - 画法在 [`super::files_view`]，新建、改名、删除、上传、下载在 [`super::files_ops`]。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use fr_channel::{Channel, FsEntry, FsStat, FsWrite};
use fr_core::i18n::tr;
use fr_core::repo::FilesKind;
use fr_core::status::{Kind, Status};
use fr_core::tf;
use futures::FutureExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{EditorState, InputEvent, InputState, Position, Search, TabSize};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::{Page, RepoView};
pub(crate) use fr_ui::copies::{copies_dir, local_file_name, modified, same_version};

/// 这么大以内的文件在编辑器里打开
pub(super) const TEXT_LIMIT: u64 = 2 << 20;
/// 这么大以内的图片直接显示
pub(super) const IMAGE_LIMIT: u64 = 20 << 20;
/// 过滤时最多列这么多个文件
const MATCH_MAX: usize = 300;
/// 开头这么多字节里有 NUL 就当成二进制
const SNIFF: usize = 8000;

/// 文件的编码。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Encoding {
    Utf8,
    Gb18030,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub(super) fn label(self) -> &'static str {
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
pub(super) struct Decoded {
    /// 换行统一成 `\n`
    pub(crate) text: String,
    pub(crate) encoding: Encoding,
    /// 开头有 BOM（写回去时照样带上）
    pub(crate) bom: bool,
    /// 换行是 CRLF（两种混着的按多的算）
    pub(crate) crlf: bool,
    /// 不能编辑的原因：写回去得不到原来的字节
    pub(crate) readonly: Option<&'static str>,
}

/// 把文件内容变成能编辑的文字；`None` 是二进制文件。
pub(super) fn decode(bytes: &[u8]) -> Option<Decoded> {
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
pub(super) fn encode(text: &str, encoding: Encoding, bom: bool, crlf: bool) -> Vec<u8> {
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

/// 按扩展名分：在编辑器里打开、当图片显示，还是不在这里显示。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    Text,
    Image(ImageFormat),
    /// 不在这里显示的文件，带着它是哪一类（「PDF 文档」「视频」……）
    Opaque(&'static str),
}

pub(super) fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

pub(super) fn classify(path: &str) -> Class {
    match extension(path).as_str() {
        "png" => Class::Image(ImageFormat::Png),
        "jpg" | "jpeg" => Class::Image(ImageFormat::Jpeg),
        "gif" => Class::Image(ImageFormat::Gif),
        "webp" => Class::Image(ImageFormat::Webp),
        "svg" => Class::Image(ImageFormat::Svg),
        "bmp" => Class::Image(ImageFormat::Bmp),
        "ico" => Class::Image(ImageFormat::Ico),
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

/// `.ts` 多半是 TypeScript，不是视频；别的视频扩展名没有歧义。
fn is_video(path: &str) -> bool {
    extension(path) != "ts"
}

/// 语法高亮用的语言名（组件库认的），和状态栏里显示的名字。
pub(super) fn language(path: &str) -> (&'static str, &'static str) {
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

/// 这种文件默认自动换行（文档、纯文本）；代码默认不换。
fn wraps(path: &str) -> bool {
    matches!(language(path).0, "markdown" | "text")
}

/// 看开头几百行猜缩进：用制表符还是空格，空格的话几个一级。
fn indent_of(text: &str) -> TabSize {
    let (mut tabs, mut twos, mut fours) = (0, 0, 0);
    for line in text.lines().take(400) {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if line.starts_with('\t') {
            tabs += 1;
        } else if spaces == 2 {
            twos += 1;
        } else if spaces == 4 {
            fours += 1;
        }
    }
    TabSize {
        tab_size: if twos > 0 && twos * 2 >= fours { 2 } else { 4 },
        hard_tabs: tabs > twos + fours,
    }
}

/// 在编辑器里打开的文件。
pub(super) struct TextDoc {
    pub(crate) editor: Entity<EditorState>,
    /// 和磁盘上一样的那份文字（换行已经统一成 `\n`）
    saved: SharedString,
    /// 有没保存的修改
    pub(crate) dirty: bool,
    pub(crate) encoding: Encoding,
    pub(crate) bom: bool,
    pub(crate) crlf: bool,
    pub(crate) readonly: Option<&'static str>,
    pub(crate) wrap: bool,
    /// 状态栏里显示的语言名
    pub(crate) language: &'static str,
    pub(crate) saving: bool,
    /// 磁盘上的被别的程序改了，这里又有没保存的修改
    pub(crate) conflict: bool,
    save_task: Option<Task<()>>,
    _subscription: Subscription,
}

/// 直接显示的图片。
pub(super) struct ImageDoc {
    pub(crate) image: Arc<Image>,
    /// 宽、高（读得出来的话）
    pub(crate) size: Option<(u32, u32)>,
}

/// 不在这里显示的文件为什么不显示。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Opaque {
    /// 这一类文件（PDF、表格、视频……）不显示
    Kind(&'static str),
    /// 内容不是文字
    Binary,
    /// 太大
    Large,
}

/// 本机上的一份副本：服务器上的文件拿默认程序打开时先下载到这里。
pub(super) struct LocalCopy {
    pub(crate) path: PathBuf,
    /// 下载好时的修改时间，之后变了就是在本机改过
    pub(crate) mtime: Option<std::time::SystemTime>,
    pub(crate) changed: bool,
    /// 下载（或者传回去）时主机上那份的属性：之后再看到的和它不一样，就是在主机上被改过
    pub(crate) remote: FsStat,
}

impl LocalCopy {
    /// 下载以后在本机改过（还没传回去）。
    pub(super) fn edited(&self) -> bool {
        self.changed || modified(&self.path) != self.mtime
    }
}

/// 删掉一份副本所在的子目录。只删 [`copies_dir`] 下面的子目录，路径不对就不动。
pub(super) fn remove_copy(copy: &LocalCopy) {
    let root = copies_dir();
    if let Some(dir) = copy.path.parent()
        && dir.parent() == Some(root.as_path())
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// 不在这里显示的文件：一张卡片，给出「用默认程序打开」「下载」。
pub(super) struct OpaqueDoc {
    pub(crate) reason: Opaque,
    /// 正在下载（或者传回去）：说明、已经传了多少、一共多少
    pub(crate) busy: Option<(SharedString, u64, u64)>,
    pub(crate) local: Option<LocalCopy>,
    pub(super) task: Option<Task<()>>,
    pub(super) poll: Option<Task<()>>,
}

pub(super) enum Body {
    Loading,
    Failed(SharedString),
    Text(TextDoc),
    Image(ImageDoc),
    Opaque(OpaqueDoc),
}

/// 一个打开的文件（编辑区上面的一个标签）。
/// 打开编辑器自带的查找条，焦点放进去。
///
/// 不能指望按键自己到编辑器：全局的 Ctrl+F 和编辑器自己的 Ctrl+F 在键位表里一样深，后登记的
/// （全局的）排在前面，编辑器收不到。所以由全局的那个把「查找」这个动作直接交给编辑器。
/// 编辑器的光标跳到 `position`，滚到看得见的地方。编辑器画过一次才知道每一行在哪（刚建的、刚切过来
/// 的页上的还没画），所以等两帧再跳。
fn jump_to(editor: Entity<EditorState>, position: Position, window: &mut Window) {
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(position, window, cx)
            });
        });
    });
}

pub(super) fn open_editor_search(editor: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
    let handle = editor.focus_handle(cx);
    handle.focus(window, cx);
    handle.dispatch_action(&Search, window, cx);
}

pub(super) struct OpenFile {
    pub(crate) id: u64,
    /// 相对仓库根
    pub(crate) path: String,
    /// 预览：再点别的文件就把它换掉
    pub(crate) preview: bool,
    pub(crate) body: Body,
    /// 载入、保存时磁盘上的样子
    pub(crate) stat: FsStat,
    /// 磁盘上的文件没了
    pub(crate) deleted: bool,
    /// 磁盘上的变了，等着重新载入（要有窗口才能做，画之前处理）
    stale: bool,
    /// 每次载入、保存加一：之前发出去的查询回来时对不上就不算数
    epoch: u64,
    load_task: Option<Task<()>>,
    stat_task: Option<Task<()>>,
    /// 读回来以后光标跳到这里（终端里按住 Ctrl 单击了带行号的路径，见 [`RepoView::show_path`]）
    jump: Option<Position>,
    /// Markdown 显示成排好的样子（预览），不是源文件（见 [`RepoView::toggle_markdown_preview`]）
    pub(crate) rendered: bool,
}

impl OpenFile {
    pub(super) fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub(super) fn text(&self) -> Option<&TextDoc> {
        match &self.body {
            Body::Text(doc) => Some(doc),
            _ => None,
        }
    }

    pub(super) fn text_mut(&mut self) -> Option<&mut TextDoc> {
        match &mut self.body {
            Body::Text(doc) => Some(doc),
            _ => None,
        }
    }

    pub(super) fn opaque_mut(&mut self) -> Option<&mut OpaqueDoc> {
        match &mut self.body {
            Body::Opaque(doc) => Some(doc),
            _ => None,
        }
    }

    /// 有没保存的修改：文字没保存，或者卡片下载到本机的那份改过、还没传回去。画界面时用，
    /// 只看记下的标记，不读磁盘。
    pub(super) fn dirty(&self) -> bool {
        match &self.body {
            Body::Text(doc) => doc.dirty,
            Body::Opaque(doc) => doc.local.as_ref().is_some_and(|copy| copy.changed),
            _ => false,
        }
    }

    /// 同 [`Self::dirty`]，本机副本现看一眼修改时间。关标签页、退出前问的时候用。
    pub(super) fn unsaved(&self) -> bool {
        match &self.body {
            Body::Text(doc) => doc.dirty,
            Body::Opaque(doc) => doc.local.as_ref().is_some_and(LocalCopy::edited),
            _ => false,
        }
    }
}

/// 树里的一行。过滤时是匹配到的一个文件。
#[derive(Clone)]
pub(super) struct TreeRow {
    pub(crate) path: String,
    pub(crate) name: SharedString,
    pub(crate) depth: usize,
    pub(crate) dir: bool,
    pub(crate) link: bool,
    /// 展开着的目录
    pub(crate) open: bool,
    /// 被 .gitignore 忽略（自己或者上面的目录）
    pub(crate) ignored: bool,
    /// 子仓库的目录
    pub(crate) repo: bool,
    /// 过滤时：所在的目录，写在名字后面
    pub(crate) parent: Option<SharedString>,
}

/// 正在进行的一批上传或者一次下载（侧栏最下面的一条）。
pub(super) struct Transfer {
    pub(crate) id: u64,
    pub(crate) label: SharedString,
    pub(crate) sent: u64,
    pub(crate) total: u64,
    /// 丢弃就是取消
    pub(super) _task: Task<()>,
}

pub(super) struct Files {
    /// 列过的目录：路径（仓库根是空字符串）→ 里面的东西，排好了序
    dirs: HashMap<String, Vec<FsEntry>>,
    listing: HashMap<String, Task<()>>,
    expanded: HashSet<String>,
    pub(crate) selected: Option<String>,
    rows: Arc<Vec<TreeRow>>,
    pub(crate) filter: Entity<InputState>,
    needle: String,
    /// 仓库里所有的文件（跟踪的，和没跟踪又没被忽略的），连同子仓库里的（前面加上子仓库的目录），
    /// 排好序；过滤时用，第一次过滤时才读
    all_files: Option<Arc<Vec<String>>>,
    all_task: Option<Task<()>>,
    /// 正在读 `all_files`
    all_loading: bool,
    /// 读 `all_files` 时的子仓库：子仓库找完以后变了的，过滤时重读
    all_subs: Vec<String>,
    pub(crate) show_ignored: bool,
    /// 被忽略的路径（`git ls-files -o -i --directory` 给的，目录不带末尾的斜杠）
    ignored: HashSet<String>,
    ignored_task: Option<Task<()>>,
    /// 子仓库的目录（相对仓库根，见 `RepoView::scan_subs`）。子仓库常被根仓库的 .gitignore 忽略，
    /// 但它是单独的仓库，不是用不着的文件：不按忽略变淡、不跟着「显示忽略的文件」藏起来，里面的
    /// 东西也不算被根仓库忽略
    repos: HashSet<String>,
    /// 有改动的文件 → 是哪种改动
    marks: HashMap<String, Kind>,
    /// 里面有改动的目录
    dirty_dirs: HashSet<String>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) focus: FocusHandle,
    /// 要在树里显示出来的路径：它上面的目录都列好以后滚过去
    reveal: Option<String>,
    pub(crate) tabs: Vec<OpenFile>,
    pub(crate) active: usize,
    next_id: u64,
    pub(crate) transfers: Vec<Transfer>,
    /// 根目录列不出来的原因
    pub(crate) error: Option<SharedString>,
    /// 根目录列过了
    pub(crate) loaded: bool,
    /// 拖着本机的文件停在哪个目录上（仓库根是空字符串）
    pub(crate) drop_target: Option<String>,
    /// 终端里单击了仓库里的路径时还没连上仓库（刚打开）：连上后再打开（见 `RepoView::show_path`）
    shown: Option<Shown>,
    /// Markdown 预览里远程主机上的图片（见 [`super::markdown`]）
    pub(crate) md_images: super::markdown::MdImages,
    /// 左栏「打开的文件」收起了
    pub(crate) open_folded: bool,
    /// 左栏「已固定」（固定的目录）收起了
    pub(crate) pinned_folded: bool,
    /// 左栏「文件」（目录树）收起了：只在有打开的文件时有这个标题
    pub(crate) tree_folded: bool,
}

/// 等着打开的仓库里的路径（见 [`Files::shown`]）：路径、行列、是不是目录。
struct Shown {
    path: String,
    at: Option<(u32, u32)>,
    dir: bool,
}

impl Files {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> (Self, Subscription) {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("按名称或路径过滤文件…")));
        let subscription = cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.files_filter_changed(cx);
            }
        });
        let files = Self {
            dirs: HashMap::new(),
            listing: HashMap::new(),
            expanded: HashSet::new(),
            selected: None,
            rows: Arc::default(),
            filter,
            needle: String::new(),
            all_files: None,
            all_task: None,
            all_loading: false,
            all_subs: Vec::new(),
            show_ignored: true,
            ignored: HashSet::new(),
            ignored_task: None,
            repos: HashSet::new(),
            marks: HashMap::new(),
            dirty_dirs: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            reveal: None,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            transfers: Vec::new(),
            error: None,
            loaded: false,
            drop_target: None,
            shown: None,
            md_images: Default::default(),
            open_folded: false,
            pinned_folded: false,
            tree_folded: false,
        };
        (files, subscription)
    }

    pub(super) fn rows(&self) -> Arc<Vec<TreeRow>> {
        self.rows.clone()
    }

    pub(super) fn filtering(&self) -> bool {
        !self.needle.is_empty()
    }

    /// 这个目录在不在：它所在的目录列过了、里面没有它才算不在；没列过的当它在。
    pub(super) fn dir_known(&self, dir: &str) -> bool {
        let (parent, name) = split(dir);
        match self.dirs.get(parent) {
            Some(entries) => entries.iter().any(|entry| entry.dir && entry.name == name),
            None => true,
        }
    }

    pub(super) fn active_tab(&self) -> Option<&OpenFile> {
        self.tabs.get(self.active)
    }

    pub(super) fn tab_mut(&mut self, id: u64) -> Option<&mut OpenFile> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub(super) fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub(super) fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// 这个文件是哪种改动（树里行尾的字母、标签上名字的颜色）。
    pub(super) fn mark(&self, path: &str) -> Option<Kind> {
        self.marks.get(path).copied()
    }

    /// 有改动的文件，按路径排好（没打开文件时列出来）。
    pub(super) fn marked(&self) -> Vec<(String, Kind)> {
        let mut list: Vec<(String, Kind)> = (self.marks.iter())
            .map(|(path, kind)| (path.clone(), *kind))
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list
    }

    pub(super) fn dir_dirty(&self, path: &str) -> bool {
        self.dirty_dirs.contains(path)
    }

    /// 这个目录里现在列着的名字（没列过为空）。
    pub(super) fn names_in(&self, dir: &str) -> Vec<String> {
        self.dirs
            .get(dir)
            .map(|entries| entries.iter().map(|entry| entry.name.clone()).collect())
            .unwrap_or_default()
    }

    /// 树里这个路径是不是目录（没列到的当成文件）。
    pub(super) fn is_dir(&self, path: &str) -> bool {
        let (parent, name) = split(path);
        self.dirs
            .get(parent)
            .and_then(|entries| entries.iter().find(|entry| entry.name == name))
            .is_some_and(|entry| entry.dir)
    }

    /// 工作区状态变了：重算哪些文件、目录要标出来。
    pub(super) fn set_status(&mut self, status: &Status) {
        self.marks.clear();
        self.dirty_dirs.clear();
        for entry in &status.entries {
            let kind = match (entry.unstaged, entry.staged) {
                (Some(Kind::Conflicted), _) => Kind::Conflicted,
                (Some(Kind::Untracked), _) => Kind::Untracked,
                (_, Some(Kind::Added)) => Kind::Added,
                (Some(kind), _) | (None, Some(kind)) => kind,
                (None, None) => continue,
            };
            self.marks.insert(entry.path.clone(), kind);
            if kind == Kind::Deleted {
                continue;
            }
            let mut dir = entry.path.as_str();
            while let Some((parent, _)) = dir.rsplit_once('/') {
                if !self.dirty_dirs.insert(parent.to_string()) {
                    break;
                }
                dir = parent;
            }
        }
    }

    /// 按现在列着的目录、展开的状态（或者过滤框里的字）重排树里的行。
    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        if self.filtering() {
            let files = self.all_files.clone().unwrap_or_default();
            // 树里列着的也搜（展开过的被忽略的目录里的）：树上看得到的都搜得到
            let mut shown = Vec::new();
            self.walk("", 0, false, &mut shown);
            rows = filter_rows(&files, shown, &self.needle);
        } else {
            self.walk("", 0, false, &mut rows);
        }
        self.rows = Arc::new(rows);
        if let Some(path) = &self.reveal
            && let Some(at) = self.rows.iter().position(|row| row.path == *path)
        {
            self.scroll.scroll_to_item(at, ScrollStrategy::Center);
            self.reveal = None;
        }
    }

    /// 子仓库的目录换了（找完子仓库时）。
    pub(super) fn set_repos(&mut self, paths: &[String]) {
        let repos: HashSet<String> = paths.iter().cloned().collect();
        if self.repos != repos {
            self.repos = repos;
            self.rebuild();
        }
    }

    fn walk(&self, dir: &str, depth: usize, inherited: bool, rows: &mut Vec<TreeRow>) {
        let Some(entries) = self.dirs.get(dir) else {
            return;
        };
        for entry in entries {
            let path = join(dir, &entry.name);
            let (repo, ignored) = tree_flags(
                entry.dir && self.repos.contains(&path),
                inherited,
                self.ignored.contains(&path),
            );
            if ignored && !self.show_ignored {
                continue;
            }
            let open = entry.dir && self.expanded.contains(&path);
            rows.push(TreeRow {
                path: path.clone(),
                name: entry.name.clone().into(),
                depth,
                dir: entry.dir,
                link: entry.link,
                open,
                ignored,
                repo,
                parent: None,
            });
            if open {
                self.walk(&path, depth + 1, ignored, rows);
            }
        }
    }
}

/// 树里一行是不是子仓库、算不算被忽略：`repo` 是子仓库的目录，`inherited` 是上面的目录被忽略了，
/// `listed` 是它自己在被忽略的清单里。子仓库自己不算被忽略，下面的行也就不跟着变淡。
/// 过滤框里的字对得上这个路径（小写）时是第几档：0 名字里有整段字，1 路径里有整段字，2 按斜杠、
/// 空格拆开的几段依次出现在路径里（`docs/design/reliab` 对得上
/// `docs/design/reliability/design-demos/reliability.html`，中间的目录可以不写）。对不上是 None。
fn match_rank(path: &str, needle: &str, parts: &[&str]) -> Option<u8> {
    let name = split(path).1;
    if name.contains(needle) {
        return Some(0);
    }
    if path.contains(needle) {
        return Some(1);
    }
    let mut from = 0;
    for part in parts {
        let at = path[from..].find(part)?;
        from += at + part.len();
    }
    (!parts.is_empty()).then_some(2)
}

/// 过滤框里的字筛出来的行。`files` 是排好序的仓库文件（`ls-files` 给的，连同子仓库里的），
/// `shown` 是树里现在列着的行：里面 `files` 没有的文件也算（被忽略的，显示被忽略的文件时）。按
/// [`match_rank`] 的档排，最多 [`MATCH_MAX`] 行。反斜杠当斜杠（Windows 上的写法）。
fn filter_rows(files: &[String], shown: Vec<TreeRow>, needle: &str) -> Vec<TreeRow> {
    let needle = needle.replace('\\', "/").to_lowercase();
    let parts: Vec<&str> = needle
        .split(|c: char| c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    let extra: Vec<(String, bool)> = shown
        .into_iter()
        .filter(|row| !row.dir && files.binary_search(&row.path).is_err())
        .map(|row| (row.path, row.ignored))
        .collect();
    let candidates = files.iter().map(|path| (path.as_str(), false)).chain(
        extra
            .iter()
            .map(|(path, ignored)| (path.as_str(), *ignored)),
    );
    let mut ranked: [Vec<TreeRow>; 3] = Default::default();
    for (path, ignored) in candidates {
        let Some(rank) = match_rank(&path.to_lowercase(), &needle, &parts) else {
            continue;
        };
        let (parent, name) = split(path);
        let row = TreeRow {
            path: path.to_string(),
            name: name.to_string().into(),
            depth: 0,
            dir: false,
            link: false,
            open: false,
            ignored,
            repo: false,
            parent: (!parent.is_empty()).then(|| parent.to_string().into()),
        };
        ranked[rank as usize].push(row);
        if ranked[0].len() >= MATCH_MAX {
            break;
        }
    }
    let mut rows: Vec<TreeRow> = ranked.into_iter().flatten().collect();
    rows.truncate(MATCH_MAX);
    rows
}

fn tree_flags(repo: bool, inherited: bool, listed: bool) -> (bool, bool) {
    (repo, !repo && (inherited || listed))
}

/// 拆成所在的目录和名字。
pub(super) fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(super) fn join(dir: &str, name: &str) -> String {
    match dir.is_empty() {
        true => name.to_string(),
        false => format!("{dir}/{name}"),
    }
}

/// 目录在前，名字不分大小写地排。
fn sort_entries(entries: &mut [FsEntry]) {
    entries.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase()));
}

impl RepoView {
    /// 仓库根在磁盘上的完整路径加上相对路径（状态栏、复制路径用）。服务器上的用 `/`，本机用 `\`。
    pub(super) fn full_path(&self, path: &str) -> String {
        fr_ui::open_with::full_path(&self.entry.path, self.entry.server.is_some(), path)
    }

    /// 没保存的文件有几个（关标签页、退出前要问）。
    pub(crate) fn unsaved_files(&self) -> usize {
        self.files.tabs.iter().filter(|tab| tab.unsaved()).count()
    }

    /// 换了界面语言：按名称过滤的框里的提示文字是建的时候定的，要重新设一遍。
    pub(super) fn retranslate_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.filter.update(cx, |state, cx| {
            state.set_placeholder(tr("按名称或路径过滤文件…"), window, cx)
        });
    }

    /// 画之前调用：在文件页上、根目录还没列过就列；等着重新载入的文件载入。
    pub(super) fn sync_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Files {
            return;
        }
        if self.channel.is_some()
            && let Some(Shown { path, at, dir }) = self.files.shown.take()
        {
            self.show_path(path, at, dir, window, cx);
        }
        if !self.files.loaded
            && self.files.error.is_none()
            && !self.files.listing.contains_key("")
            && self.channel.is_some()
        {
            self.list_dir(String::new(), cx);
            self.load_ignored(cx);
        }
        let stale: Vec<u64> = self
            .files
            .tabs
            .iter_mut()
            .filter_map(|tab| std::mem::take(&mut tab.stale).then_some(tab.id))
            .collect();
        for id in stale {
            self.load_file(id, window, cx);
        }
    }

    /// 切到文件页时：焦点放到打开的文件上，没有就放到树上。
    pub(super) fn focus_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.files.active_tab().and_then(OpenFile::text) {
            Some(doc) => doc.editor.focus_handle(cx).focus(window, cx),
            None => self.files.focus.focus(window, cx),
        }
    }

    /// 键盘焦点是不是在文件页里（树、过滤框或者编辑器）。
    pub(super) fn files_focused(&self, window: &Window, cx: &App) -> bool {
        self.files.focus.is_focused(window)
            || self.files.filter.focus_handle(cx).is_focused(window)
            || self
                .files
                .tabs
                .iter()
                .filter_map(OpenFile::text)
                .any(|doc| doc.editor.focus_handle(cx).is_focused(window))
    }

    /// 列一个目录（相对仓库根，空字符串是根）。
    pub(super) fn list_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.fs_list(&self.entry.path, &dir);
        let key = dir.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.files.listing.remove(&dir);
                match result {
                    Ok(mut entries) => {
                        sort_entries(&mut entries);
                        if dir.is_empty() {
                            this.files.loaded = true;
                            this.files.error = None;
                        }
                        this.files.dirs.insert(dir, entries);
                    }
                    Err(err) if dir.is_empty() => {
                        this.files.error =
                            Some(tf!("读取目录失败：{err}", err = format!("{:#}", err)).into());
                    }
                    // 目录没了（被删、被改名）：收起来
                    Err(_) => {
                        this.files.dirs.remove(&dir);
                        this.files.expanded.remove(&dir);
                    }
                }
                this.files.rebuild();
                cx.notify();
            })
            .ok();
        });
        self.files.listing.insert(key, task);
    }

    /// 读一遍被忽略的路径（树里变淡的那些）。
    fn load_ignored(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.repo_files(&self.entry.path, FilesKind::Ignored);
        self.files.ignored_task = Some(cx.spawn(async move |this, cx| {
            let Ok(list) = request.await else {
                return;
            };
            let ignored: HashSet<String> = (list.iter())
                .map(|path| path.trim_end_matches('/').to_string())
                .collect();
            this.update(cx, |this, cx| {
                if this.files.ignored != ignored {
                    this.files.ignored = ignored;
                    this.files.rebuild();
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// 读一遍仓库里所有的文件（过滤用），子仓库里的也读：子仓库常被根仓库忽略，根仓库的
    /// `ls-files` 里没有它们，树上看得到却搜不到。
    fn load_all_files(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let subs = self.sub_paths().to_vec();
        let request = channel.repo_files(&self.entry.path, FilesKind::All);
        let sub_requests: Vec<_> = subs
            .iter()
            .map(|sub| channel.repo_files(&self.sub_path(sub), FilesKind::All))
            .collect();
        self.files.all_subs = subs.clone();
        self.files.all_loading = true;
        self.files.all_task = Some(cx.spawn(async move |this, cx| {
            let out = match request.await {
                Ok(out) => out,
                Err(err) => {
                    log::warn!("无法列出仓库里的文件：{err:#}");
                    // 下次改过滤框里的字时再读
                    this.update(cx, |this, _| this.files.all_loading = false)
                        .ok();
                    return;
                }
            };
            let mut outs: Vec<(Option<&String>, Vec<String>)> = vec![(None, out)];
            for (sub, out) in subs
                .iter()
                .zip(futures::future::join_all(sub_requests).await)
            {
                match out {
                    Ok(out) => outs.push((Some(sub), out)),
                    Err(err) => log::warn!("无法列出子仓库 {sub} 的文件：{err:#}"),
                }
            }
            let mut files: Vec<String> = Vec::new();
            for (prefix, out) in outs {
                files.extend(
                    (out.into_iter())
                        // 没跟踪的子仓库列成「目录/」，注册过的子模块列成一项：里面的文件另外读
                        .filter(|path| {
                            !path.ends_with('/')
                                && !(prefix.is_none() && subs.iter().any(|sub| sub == path))
                        })
                        .map(|path| match prefix {
                            Some(sub) => format!("{sub}/{path}"),
                            None => path,
                        }),
                );
            }
            files.sort_unstable();
            files.dedup();
            this.update(cx, |this, cx| {
                this.files.all_files = Some(Arc::new(files));
                this.files.all_loading = false;
                this.files.rebuild();
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn files_filter_changed(&mut self, cx: &mut Context<Self>) {
        let needle = self.files.filter.read(cx).value().trim().to_string();
        if needle == self.files.needle {
            return;
        }
        self.files.needle = needle;
        // 没读过的读；读的时候子仓库还没找完（或者后来变了）的重读
        let stale = self.files.all_files.is_none() || self.files.all_subs != self.sub_paths();
        if self.files.filtering() && stale && !self.files.all_loading {
            self.load_all_files(cx);
        }
        self.files.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.files.rebuild();
        cx.notify();
    }

    /// 仓库有变化、或者刚做完改动：重列展开着的目录，再看一遍打开的文件。
    pub(super) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        if !self.files.loaded && self.files.tabs.is_empty() {
            return;
        }
        if self.files.loaded {
            // 收起来的目录不留着：下次展开时重新列
            let expanded = self.files.expanded.clone();
            self.files
                .dirs
                .retain(|dir, _| dir.is_empty() || expanded.contains(dir));
            let dirs: Vec<String> = self.files.dirs.keys().cloned().collect();
            for dir in dirs {
                self.list_dir(dir, cx);
            }
            self.load_ignored(cx);
            if self.files.all_files.is_some() {
                self.load_all_files(cx);
            }
        }
        self.check_open_files(cx);
    }

    /// 工作区状态读回来了：树里的标记跟着变。
    pub(super) fn files_status_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(status) = &self.status {
            self.files.set_status(status);
        }
        if self.page == Page::Files || self.files.loaded {
            self.refresh_files(cx);
        }
    }

    /// 看一遍打开的文件在磁盘上变了没有。
    fn check_open_files(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        for tab in &mut self.files.tabs {
            let saving = tab.text().is_some_and(|doc| doc.saving);
            if saving || matches!(tab.body, Body::Loading) {
                continue;
            }
            let (id, epoch) = (tab.id, tab.epoch);
            let request = channel.fs_stat(&repo, &tab.path);
            tab.stat_task = Some(cx.spawn(async move |this, cx| {
                let Ok(stat) = request.await else {
                    return;
                };
                this.update(cx, |this, cx| this.file_stat_checked(id, epoch, stat, cx))
                    .ok();
            }));
        }
    }

    fn file_stat_checked(&mut self, id: u64, epoch: u64, stat: FsStat, cx: &mut Context<Self>) {
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        // 查的这段时间里重新载入过、保存过：这次查到的是之前的样子，不算数
        if tab.epoch != epoch {
            return;
        }
        if !stat.exists {
            if !tab.deleted {
                tab.deleted = true;
                cx.notify();
            }
            return;
        }
        let same = stat.mtime == tab.stat.mtime && stat.size == tab.stat.size;
        if same && !tab.deleted {
            return;
        }
        tab.deleted = false;
        match tab.text_mut() {
            Some(doc) if doc.dirty => doc.conflict = true,
            // 没有没保存的修改：直接换成磁盘上的
            _ => tab.stale = true,
        }
        cx.notify();
    }

    // ---------- 树 ----------

    /// 点树里的一行。目录是展开、收起；文件单击预览，双击留下。
    pub(super) fn click_tree_row(
        &mut self,
        row: &TreeRow,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files.selected = Some(row.path.clone());
        self.files.focus.focus(window, cx);
        if row.dir {
            self.toggle_dir(row.path.clone(), cx);
        } else {
            self.open_file(row.path.clone(), clicks < 2, window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if !self.files.expanded.remove(&dir) {
            self.expand_dir(dir, cx);
            return;
        }
        self.files.rebuild();
        cx.notify();
    }

    pub(super) fn expand_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        self.files.expanded.insert(dir.clone());
        if !self.files.dirs.contains_key(&dir) {
            self.list_dir(dir, cx);
        }
        self.files.rebuild();
        cx.notify();
    }

    /// 全部折叠。
    pub(super) fn collapse_tree(&mut self, cx: &mut Context<Self>) {
        self.files.expanded.clear();
        self.files.rebuild();
        cx.notify();
    }

    pub(super) fn toggle_show_ignored(&mut self, cx: &mut Context<Self>) {
        self.files.show_ignored = !self.files.show_ignored;
        self.files.rebuild();
        cx.notify();
    }

    /// 文件页左栏固定的目录（相对仓库根），按固定的先后。
    pub(super) fn pinned_dirs(&self, cx: &App) -> Vec<String> {
        (self.app.read(cx).settings.memo(&self.entry))
            .map(|memo| memo.pinned_dirs.clone())
            .unwrap_or_default()
    }

    /// 固定、取消固定一个目录（文件页左栏「已固定」）。
    pub(super) fn toggle_pinned_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        let entry = self.entry.clone();
        self.app.update(cx, |app, cx| {
            app.edit_memo(&entry, cx, |memo| {
                match memo.pinned_dirs.iter().position(|pinned| *pinned == dir) {
                    Some(at) => drop(memo.pinned_dirs.remove(at)),
                    None => memo.pinned_dirs.push(dir),
                }
            })
        });
        cx.notify();
    }

    /// 点了「已固定」里的目录：在目录树里显示出来、展开，焦点给目录树。在过滤着的先清掉过滤。
    pub(super) fn go_to_pinned_dir(
        &mut self,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.filtering() {
            self.files
                .filter
                .update(cx, |filter, cx| filter.set_value("", window, cx));
            self.files_filter_changed(cx);
        }
        self.files.tree_folded = false;
        // 它（或者上面的目录）被忽略、树里又不显示忽略项：打开显示，不然树里找不到它
        let ignored = |path: &str| self.files.ignored.contains(path);
        let mut at = dir.as_str();
        let mut hidden = ignored(at);
        while !hidden && let Some((parent, _)) = at.rsplit_once('/') {
            at = parent;
            hidden = ignored(at);
        }
        if hidden && !self.files.show_ignored {
            self.toggle_show_ignored(cx);
        }
        self.reveal_in_tree(&dir, cx);
        self.expand_dir(dir, cx);
        self.files.focus.focus(window, cx);
    }

    /// 在树里显示出这个路径：上面的目录都展开，选中它，滚到看得见的地方。
    pub(super) fn reveal_in_tree(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.files.filtering() {
            return;
        }
        let mut dir = String::new();
        let (parents, _) = split(path);
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            dir = join(&dir, part);
            self.files.expanded.insert(dir.clone());
            if !self.files.dirs.contains_key(&dir) && !self.files.listing.contains_key(&dir) {
                self.list_dir(dir.clone(), cx);
            }
        }
        self.files.selected = Some(path.to_string());
        self.files.reveal = Some(path.to_string());
        self.files.rebuild();
        cx.notify();
    }

    /// 树上的按键：上下移动，左右收起、展开，回车打开，F2 改名，Delete 删除。
    pub(super) fn tree_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.files.focus.is_focused(window) {
            return;
        }
        let rows = self.files.rows();
        if rows.is_empty() {
            return;
        }
        let current = self
            .files
            .selected
            .as_ref()
            .and_then(|path| rows.iter().position(|row| row.path == *path));
        let key = event.keystroke.key.as_str();
        let move_to = |this: &mut Self, at: usize, cx: &mut Context<Self>| {
            this.files.selected = Some(rows[at].path.clone());
            this.files
                .scroll
                .scroll_to_item(at, ScrollStrategy::Nearest);
            cx.notify();
        };
        const PAGE: usize = 15;
        match (key, current) {
            ("down", _) => {
                let at = current.map_or(0, |at| (at + 1).min(rows.len() - 1));
                move_to(self, at, cx);
            }
            ("up", _) => move_to(self, current.map_or(0, |at| at.saturating_sub(1)), cx),
            ("pagedown", _) => {
                let at = current.map_or(0, |at| (at + PAGE).min(rows.len() - 1));
                move_to(self, at, cx);
            }
            ("pageup", _) => move_to(self, current.map_or(0, |at| at.saturating_sub(PAGE)), cx),
            ("home", _) => move_to(self, 0, cx),
            ("end", _) => move_to(self, rows.len() - 1, cx),
            ("right", Some(at)) if rows[at].dir && !rows[at].open => {
                self.expand_dir(rows[at].path.clone(), cx);
            }
            ("left", Some(at)) if rows[at].dir && rows[at].open => {
                self.toggle_dir(rows[at].path.clone(), cx);
            }
            // 已经收着的目录、文件：跳到上一层
            ("left", Some(at)) => {
                let (parent, _) = split(&rows[at].path);
                if let Some(at) = rows.iter().position(|row| row.path == parent) {
                    move_to(self, at, cx);
                }
            }
            ("enter" | "space", Some(at)) => {
                let row = rows[at].clone();
                let clicks = if key == "enter" { 2 } else { 1 };
                self.click_tree_row(&row, clicks, window, cx);
            }
            ("f2", Some(at)) => self.rename_dialog(rows[at].path.clone(), window, cx),
            ("delete", Some(at)) => self.delete_dialog(rows[at].path.clone(), window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---------- 打开的文件 ----------

    /// 打开一个文件。`preview` 为真是预览：占用「预览」的那个标签（没有就新开一个）。
    pub(super) fn open_file(
        &mut self,
        path: String,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self.files.tabs.iter().position(|tab| tab.path == path) {
            self.files.active = at;
            if !preview {
                self.files.tabs[at].preview = false;
            }
            cx.notify();
            return;
        }
        let id = self.files.next_id();
        let tab = OpenFile {
            id,
            path,
            preview,
            body: Body::Loading,
            stat: FsStat::default(),
            deleted: false,
            stale: false,
            epoch: 0,
            load_task: None,
            stat_task: None,
            jump: None,
            rendered: false,
        };
        // 预览的那个标签（没改过的）换成这个文件，位置不变
        let reuse = self
            .files
            .tabs
            .iter()
            .position(|tab| tab.preview && !tab.unsaved());
        match reuse {
            Some(at) => {
                let old = std::mem::replace(&mut self.files.tabs[at], tab);
                self.forget_tab(old);
                self.files.active = at;
            }
            None => {
                self.files.tabs.push(tab);
                self.files.active = self.files.tabs.len() - 1;
            }
        }
        self.load_file(id, window, cx);
        cx.notify();
    }

    /// 打开 Markdown 的预览（树里右键「打开预览」）：切到文件页，打开它，显示成排好的样子。
    pub(super) fn preview_markdown(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_page(Page::Files, window, cx);
        self.open_file(path.clone(), false, window, cx);
        if let Some(tab) = self.files.tabs.iter_mut().find(|tab| tab.path == path) {
            tab.rendered = true;
        }
        self.reveal_in_tree(&path, cx);
        self.files.md_images.clear();
        self.start_md_images(cx);
        cx.notify();
    }

    /// 现在能不能切 Markdown 预览：在文件页上，当前打开的是读出了文字的 Markdown（命令面板按它灰）。
    pub fn can_preview_markdown(&self) -> bool {
        self.page == Page::Files
            && (self.files.tabs.get(self.files.active))
                .is_some_and(|tab| fr_ui::open_with::is_markdown(&tab.path) && tab.text().is_some())
    }

    /// 当前的 Markdown 在预览和源文件之间切换（工具栏的「预览」、Ctrl+Shift+V）。不是 Markdown、
    /// 不在文件页上时不做什么。
    pub fn toggle_markdown_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_preview_markdown() {
            return;
        }
        let Some(tab) = self.files.tabs.get_mut(self.files.active) else {
            return;
        };
        tab.rendered = !tab.rendered;
        // 回到源文件：焦点放回编辑器，接着就能打字
        if !tab.rendered
            && let Some(doc) = tab.text()
        {
            doc.editor.focus_handle(cx).focus(window, cx);
        }
        // 打开预览时图片重新读（主机上可能换过）
        let rendered = tab.rendered;
        if rendered {
            self.files.md_images.clear();
            self.start_md_images(cx);
        }
        log::info!("Markdown 换成{}", if rendered { "预览" } else { "源文件" });
        cx.notify();
    }

    /// 从 Git 页过来：切到文件页，打开这个文件并在树里显示出来。
    pub(super) fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Files, window, cx);
        self.open_file(path.clone(), false, window, cx);
        self.reveal_in_tree(&path, cx);
    }

    /// 终端里按住 Ctrl 单击了仓库里的 `path`（相对仓库根，`/` 分隔）：切到文件页打开它，带行号的
    /// （`at`，从 1 起）光标跳到那一行；目录在树里展开、选中；仓库根（空的）只切到文件页。
    pub fn show_path(
        &mut self,
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!("从终端打开仓库里的 {path}（行列 {at:?}）");
        // 仓库刚打开、还没连上：读不了文件、列不了目录，连上后再来（见 `sync_files`）
        if self.channel.is_none() {
            self.files.shown = Some(Shown { path, at, dir });
            self.show_page(Page::Files, window, cx);
            return;
        }
        if dir || path.is_empty() {
            self.show_page(Page::Files, window, cx);
            if !path.is_empty() {
                self.expand_dir(path.clone(), cx);
                self.reveal_in_tree(&path, cx);
            }
            return;
        }
        self.show_file(path.clone(), window, cx);
        let Some((line, col)) = at else {
            return;
        };
        let position = Position::new(line.saturating_sub(1), col.saturating_sub(1));
        let Some(tab) = self.files.tabs.iter_mut().find(|tab| tab.path == path) else {
            return;
        };
        match tab.text().map(|doc| doc.editor.clone()) {
            Some(editor) => jump_to(editor, position, window),
            None => tab.jump = Some(position),
        }
    }

    /// 读文件内容，读回来按种类显示。已经在编辑器里开着的（磁盘上变了）重用那个编辑器。
    pub(super) fn load_file(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(channel), Some(tab)) = (self.channel.clone(), self.files.tab_mut(id)) else {
            return;
        };
        let (repo, path) = (self.entry.path.clone(), tab.path.clone());
        let class = classify(&path);
        let request = match class {
            // 不显示的那几类不用读内容，看一眼大小就行
            Class::Opaque(_) => {
                let stat = channel.fs_stat(&repo, &path);
                async move { Ok((stat.await?, Vec::new())) }.boxed()
            }
            Class::Image(_) => channel.fs_open(&repo, &path, IMAGE_LIMIT),
            Class::Text => channel.fs_open(&repo, &path, TEXT_LIMIT),
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        tab.epoch += 1;
        tab.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |this, window, cx| {
                this.file_loaded(id, class, result, window, cx)
            })
            .ok();
        }));
    }

    fn file_loaded(
        &mut self,
        id: u64,
        class: Class,
        result: anyhow::Result<(FsStat, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        tab.epoch += 1;
        cx.notify();
        // 重新读的这段时间里打了字（开始读时没有修改），或者卡片下载到本机的那份改过、还没传回去：
        // 读回来的结果（新内容、读不了、变大、换了种类）一律不换掉编辑器和卡片，磁盘上的这一版也
        // 不记成草稿保存的基准（普通保存仍和打字前的那一版比）。和磁盘被别的程序改了、这里又有修改
        // 时一样，提示冲突让用户选
        let dirty_text = tab.text().is_some_and(|doc| doc.dirty);
        if dirty_text || tab.unsaved() {
            match &result {
                Ok((stat, _)) if !stat.exists => tab.deleted = true,
                // 卡片：主机上的属性照记，传回去前和副本下载时的比（见 `upload_back`）
                Ok((stat, _)) if !dirty_text => {
                    tab.stat = *stat;
                    tab.deleted = false;
                }
                _ => {}
            }
            if let Some(doc) = tab.text_mut() {
                doc.conflict = true;
            }
            return;
        }
        let (stat, bytes) = match result {
            Ok((stat, _)) if !stat.exists => {
                tab.body = Body::Failed(tr("文件不存在。").into());
                return;
            }
            Ok(loaded) => loaded,
            Err(err) => {
                tab.body =
                    Body::Failed(tf!("读取文件失败：{err}", err = format!("{:#}", err)).into());
                return;
            }
        };
        tab.stat = stat;
        tab.deleted = false;
        // 显示成卡片。卡片已经在了（重新读了一遍）：只换原因，下载好的本机副本留着
        let opaque = |tab: &mut OpenFile, reason| match &mut tab.body {
            Body::Opaque(doc) => doc.reason = reason,
            body => {
                *body = Body::Opaque(OpaqueDoc {
                    reason,
                    busy: None,
                    local: None,
                    task: None,
                    poll: None,
                })
            }
        };
        let limit = match class {
            Class::Image(_) => IMAGE_LIMIT,
            _ => TEXT_LIMIT,
        };
        // 不再显示成卡片了（比如文件改小了，能直接显示了）：本机没改过的副本删掉；改过的留着，
        // 免得丢了还没传回去的修改
        let to_card = matches!(class, Class::Opaque(_)) || stat.size > limit;
        if !to_card
            && let Body::Opaque(OpaqueDoc {
                local: Some(copy), ..
            }) = &tab.body
            && !copy.edited()
        {
            remove_copy(copy);
        }
        let decoded = match class {
            Class::Opaque(kind) => {
                opaque(tab, Opaque::Kind(kind));
                return;
            }
            _ if stat.size > limit => {
                opaque(tab, Opaque::Large);
                return;
            }
            Class::Image(format) => {
                let size = image::ImageReader::new(std::io::Cursor::new(&bytes))
                    .with_guessed_format()
                    .ok()
                    .and_then(|reader| reader.into_dimensions().ok());
                tab.body = Body::Image(ImageDoc {
                    image: Arc::new(Image::from_bytes(format, bytes)),
                    size,
                });
                return;
            }
            Class::Text => match decode(&bytes) {
                Some(decoded) => decoded,
                None => {
                    opaque(tab, Opaque::Binary);
                    return;
                }
            },
        };
        let path = tab.path.clone();
        let text: SharedString = decoded.text.into();
        // 已经开着（没有修改，有修改的上面已经提示冲突了）：换内容，光标和滚动的位置尽量留在原处
        if let Some(doc) = tab.text_mut() {
            let editor = doc.editor.clone();
            doc.saved = text.clone();
            doc.dirty = false;
            doc.conflict = false;
            doc.encoding = decoded.encoding;
            doc.bom = decoded.bom;
            doc.crlf = decoded.crlf;
            doc.readonly = decoded.readonly;
            editor.update(cx, |state, cx| {
                let (cursor, scroll): (Position, _) =
                    (state.cursor_position(), state.scroll_offset());
                state.set_value(text, window, cx);
                state.set_cursor_position(cursor, window, cx);
                state.set_scroll_offset(scroll, cx);
            });
            if let Some(position) = tab.jump.take() {
                jump_to(editor, position, window);
            }
            return;
        }
        let (lang, label) = language(&path);
        let wrap = wraps(&path);
        let indent = indent_of(&text);
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang)
                .line_number(true)
                .searchable(true)
                .soft_wrap(wrap)
                .tab_size(indent)
        });
        editor.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        let subscription = cx.subscribe(&editor, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.file_edited(id, cx);
            }
        });
        let focus = self.page == Page::Files && self.files.active_tab().is_some_and(|t| t.id == id);
        if focus
            && !self.files.filter.focus_handle(cx).is_focused(window)
            && !self.files.focus.is_focused(window)
        {
            editor.focus_handle(cx).focus(window, cx);
        }
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        if let Some(position) = tab.jump.take() {
            jump_to(editor.clone(), position, window);
        }
        tab.body = Body::Text(TextDoc {
            editor,
            saved: text,
            dirty: false,
            encoding: decoded.encoding,
            bom: decoded.bom,
            crlf: decoded.crlf,
            readonly: decoded.readonly,
            wrap,
            language: label,
            saving: false,
            conflict: false,
            save_task: None,
            _subscription: subscription,
        });
    }

    /// 编辑器里的内容变了：算一下和磁盘上的还一不一样；预览的标签改过就留下。
    fn file_edited(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let Some(doc) = tab.text_mut() else {
            return;
        };
        let dirty = {
            let state = doc.editor.read(cx);
            state.text().len() != doc.saved.len() || state.value() != doc.saved
        };
        if dirty != doc.dirty {
            doc.dirty = dirty;
            // 撤销回和磁盘上一样了：冲突的提示也不用留着
            if !dirty {
                doc.conflict = false;
            }
            cx.notify();
        }
        if dirty && tab.preview {
            tab.preview = false;
            cx.notify();
        }
    }

    pub(super) fn select_file_tab(
        &mut self,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if at >= self.files.tabs.len() {
            return;
        }
        self.files.active = at;
        self.focus_files(window, cx);
        cx.notify();
    }

    /// 关掉一个打开的文件。有没保存的修改（包括卡片下载到本机、改过还没传回去的那份）先问。
    /// 各处关标签页（标签上的 ×、Ctrl+W、磁盘文件删了的横幅上的「关闭」）都走这里。
    pub(super) fn close_file_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.files.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        if !tab.unsaved() {
            self.drop_file_tab(id, window, cx);
            return;
        }
        let name = tab.name().to_string();
        let description = match tab.text() {
            Some(_) => tr("关闭将丢失未保存的修改。"),
            None => tr("本机副本的修改尚未上传，关闭后将删除副本。"),
        };
        self.confirm(
            tf!("放弃对 {name} 的修改？", name),
            description,
            tr("放弃修改"),
            window,
            cx,
            move |this, window, cx| this.drop_file_tab(id, window, cx),
        );
    }

    /// Ctrl+F 在文件页上：在显示着的文件里查找；没有打开文本文件（一个都没开、开的是图片）时
    /// 把焦点放到按名称过滤文件的框里。Markdown 正预览着的先回到源文件（查找条在编辑器上）。
    pub(super) fn find_in_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 预览着：先回到源文件。编辑器这时还不在画面上，查找条要等它画出来再开（同 `jump_to`）
        let active = self.files.active;
        let was_rendered = self
            .files
            .tabs
            .get_mut(active)
            .map(|tab| std::mem::replace(&mut tab.rendered, false))
            .unwrap_or(false);
        let doc = self.files.active_tab().and_then(OpenFile::text);
        match doc.map(|doc| doc.editor.clone()) {
            Some(editor) if was_rendered => {
                cx.notify();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, cx| open_editor_search(&editor, window, cx));
                });
            }
            Some(editor) => open_editor_search(&editor, window, cx),
            None => self.files.filter.focus_handle(cx).focus(window, cx),
        }
    }

    /// 关掉显示着的那个文件（Ctrl+W）；一个都没开着时返回假，由调用的地方关仓库标签页。
    pub fn close_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Files {
            return false;
        }
        match self.files.active_tab().map(|tab| tab.id) {
            Some(id) => {
                self.close_file_tab(id, window, cx);
                true
            }
            None => false,
        }
    }

    pub(super) fn drop_file_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.files.tab_index(id) else {
            return;
        };
        let tab = self.files.tabs.remove(at);
        self.forget_tab(tab);
        if at < self.files.active || self.files.active >= self.files.tabs.len() {
            self.files.active = self.files.active.saturating_sub(1);
        }
        if self.page == Page::Files {
            self.focus_files(window, cx);
        }
        cx.notify();
    }

    /// 标签关掉以后的收尾：下载到本机的那份副本删掉。
    fn forget_tab(&mut self, tab: OpenFile) {
        if let Body::Opaque(OpaqueDoc {
            local: Some(copy), ..
        }) = &tab.body
        {
            remove_copy(copy);
        }
    }

    /// 保存显示着的文件（Ctrl+S、工具栏的「保存」）。
    pub fn save_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Files {
            return;
        }
        if let Some(id) = self.files.active_tab().map(|tab| tab.id) {
            self.save_file(id, false, window, cx);
        }
    }

    /// 保存。`overwrite` 为真是不管磁盘上的变没变，直接换掉。
    pub(super) fn save_file(
        &mut self,
        id: u64,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), repo) = (self.channel.clone(), self.entry.path.clone()) else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let (path, stat, deleted) = (tab.path.clone(), tab.stat, tab.deleted);
        let Some(doc) = tab.text_mut() else {
            return;
        };
        if doc.saving || doc.readonly.is_some() || (!doc.dirty && !deleted) {
            return;
        }
        let text = doc.editor.read(cx).value();
        let bytes = encode(&text, doc.encoding, doc.bom, doc.crlf);
        let params = FsWrite {
            repo,
            path,
            // 文件被删了又保存：重新写出来，只新建。这期间别处又建了同名的不盖掉它（报已存在，之后
            // 查到磁盘上有了就提示冲突，让用户选覆盖还是用磁盘上的）
            create: deleted && !overwrite,
            expect: (!overwrite && !deleted).then(|| stat.into()),
        };
        let request = channel.fs_write(params, bytes);
        doc.saving = true;
        doc.save_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.files.tab_mut(id) else {
                    return;
                };
                tab.epoch += 1;
                cx.notify();
                let written = match result {
                    Ok(written) => written,
                    Err(err) => {
                        if let Some(doc) = tab.text_mut() {
                            doc.saving = false;
                        }
                        let text = tf!("保存失败：{err}", err = format!("{:#}", err));
                        window.push_notification(Notification::error(text).autohide(false), cx);
                        return;
                    }
                };
                if !written.conflict {
                    tab.stat = written.stat;
                    tab.deleted = false;
                    tab.preview = false;
                }
                let Some(doc) = tab.text_mut() else {
                    return;
                };
                doc.saving = false;
                doc.conflict = written.conflict;
                if !written.conflict {
                    // 保存的这段时间里可能又改了
                    doc.dirty = doc.editor.read(cx).value() != text;
                    doc.saved = text;
                    // 本地修改里多了（或者少了）这个文件
                    this.refresh(cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// 冲突提示里的「使用磁盘上的版本」：丢掉这里的修改，重新载入。
    pub(super) fn reload_file(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::text_mut) {
            doc.dirty = false;
            doc.conflict = false;
        }
        self.load_file(id, window, cx);
    }

    /// 冲突提示里的「保留我的修改」：提示收起来，之后保存时直接换掉磁盘上的。
    pub(super) fn keep_mine(&mut self, id: u64, cx: &mut Context<Self>) {
        let (Some(channel), repo) = (self.channel.clone(), self.entry.path.clone()) else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        if let Some(doc) = tab.text_mut() {
            doc.conflict = false;
        }
        // 记下磁盘上现在的样子：再保存时和它比
        let (path, epoch) = (tab.path.clone(), tab.epoch);
        let request = channel.fs_stat(&repo, &path);
        tab.stat_task = Some(cx.spawn(async move |this, cx| {
            let Ok(stat) = request.await else {
                return;
            };
            this.update(cx, |this, _| {
                if let Some(tab) = this.files.tab_mut(id)
                    && tab.epoch == epoch
                    && stat.exists
                {
                    tab.stat = stat;
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// 状态栏里的「自动换行」。
    pub(super) fn toggle_wrap(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::text_mut) else {
            return;
        };
        doc.wrap = !doc.wrap;
        let wrap = doc.wrap;
        doc.editor
            .update(cx, |state, cx| state.set_soft_wrap(wrap, window, cx));
        cx.notify();
    }

    /// 改名、删除以后：打开着的文件跟着改路径（`to` 为 None 是删了，关掉）。
    pub(super) fn files_moved(
        &mut self,
        from: &str,
        to: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inside = |path: &str| path == from || path.starts_with(&format!("{from}/"));
        let moved = |path: &str, to: &str| format!("{to}{}", &path[from.len()..]);
        match to {
            Some(to) => {
                for tab in &mut self.files.tabs {
                    if inside(&tab.path) {
                        tab.path = moved(&tab.path, to);
                        tab.epoch += 1;
                    }
                }
                // 展开着的目录也跟着改名
                let expanded: Vec<String> = self.files.expanded.drain().collect();
                self.files.expanded = expanded
                    .into_iter()
                    .map(|dir| if inside(&dir) { moved(&dir, to) } else { dir })
                    .collect();
                if self.files.selected.as_deref().is_some_and(inside) {
                    let selected = self.files.selected.take().unwrap_or_default();
                    self.files.selected = Some(moved(&selected, to));
                }
                // 左栏固定的目录（它自己、它下面的）也跟着改名，不然按旧路径变淡
                if self.pinned_dirs(cx).iter().any(|dir| inside(dir)) {
                    let entry = self.entry.clone();
                    self.app.update(cx, |app, cx| {
                        app.edit_memo(&entry, cx, |memo| {
                            for dir in &mut memo.pinned_dirs {
                                if inside(dir) {
                                    *dir = moved(dir, to);
                                }
                            }
                        })
                    });
                }
            }
            None => {
                // 没保存的不关：标成磁盘上已删除，留着草稿（保存时重新创建，关时照常先问）
                let mut gone = Vec::new();
                for tab in &mut self.files.tabs {
                    if !inside(&tab.path) {
                        continue;
                    }
                    if tab.unsaved() {
                        tab.deleted = true;
                        tab.epoch += 1;
                    } else {
                        gone.push(tab.id);
                    }
                }
                for id in gone {
                    self.drop_file_tab(id, window, cx);
                }
                self.files.expanded.retain(|dir| !inside(dir));
                if self.files.selected.as_deref().is_some_and(inside) {
                    self.files.selected = None;
                }
            }
        }
        // 列着的目录按新的名字重新列
        self.files.dirs.retain(|dir, _| !inside(dir));
        self.refresh(cx);
        self.refresh_files(cx);
    }

    pub(super) fn files_channel(&self) -> Option<(Channel, String)> {
        Some((self.channel.clone()?, self.entry.path.clone()))
    }
}

#[cfg(test)]
mod tests {
    // 不能 `use super::*`：界面库也有一个叫 test 的宏，会盖掉标准的 #[test]
    use super::{
        Class, Encoding, TreeRow, classify, decode, encode, extension, filter_rows, indent_of,
        language, local_file_name, tree_flags,
    };
    use fr_core::i18n::tr;
    use gpui_kit::ImageFormat;

    #[test]
    fn 过滤时子仓库里的_树里列着的被忽略的文件都搜得到_不重复() {
        let tree_row = |path: &str, dir: bool, ignored: bool| TreeRow {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().to_string().into(),
            depth: 0,
            dir,
            link: false,
            open: false,
            ignored,
            repo: false,
            parent: None,
        };
        // ls-files 给的（连同子仓库 docs 里的），排好序
        let files: Vec<String> = [
            "README.md",
            "docs/design/reliability/design-demos/reliability.html",
            "src/main.rs",
        ]
        .map(String::from)
        .to_vec();
        // 树里展开着被忽略的 target/debug
        let shown = || {
            vec![
                tree_row("src", true, false),
                tree_row("src/main.rs", false, false),
                tree_row("target", true, true),
                tree_row("target/debug/app.exe", false, true),
            ]
        };
        let found = |needle: &str| -> Vec<(String, bool)> {
            filter_rows(&files, shown(), needle)
                .into_iter()
                .map(|row| (row.path, row.ignored))
                .collect()
        };
        let html = "docs/design/reliability/design-demos/reliability.html".to_string();
        // 中间的目录（design-demos）可以不写
        assert_eq!(
            found("docs/design/reliability/reliab"),
            [(html.clone(), false)]
        );
        assert_eq!(
            found("docs/design/reliability/design-demos/reliab"),
            [(html.clone(), false)]
        );
        assert_eq!(found("Reliability.HTML"), [(html.clone(), false)]);
        // 几段要按顺序出现
        assert_eq!(found("html demos"), []);
        assert_eq!(found("demos html"), [(html.clone(), false)]);
        // 反斜杠当斜杠
        assert_eq!(found(r"design\reliability"), [(html, false)]);
        // 树里列着的被忽略的文件，照样变淡
        assert_eq!(found("app.exe"), [("target/debug/app.exe".into(), true)]);
        // 两边都有的只出一次，目录不算
        assert_eq!(found("main"), [("src/main.rs".into(), false)]);
        assert_eq!(found("target"), [("target/debug/app.exe".into(), true)]);
    }

    #[test]
    fn 过滤的排序_名字里有的_路径里有整段的_依次对上几段的() {
        // 和 ls-files 读回来的一样排好序
        let files: Vec<String> = ["a/m/ain.rs", "a/main/x.rs", "src/main.rs"]
            .map(String::from)
            .to_vec();
        let paths: Vec<String> = filter_rows(&files, Vec::new(), "main")
            .into_iter()
            .map(|row| row.path)
            .collect();
        assert_eq!(paths, ["src/main.rs", "a/main/x.rs"]);
        let paths: Vec<String> = filter_rows(&files, Vec::new(), "a/ain")
            .into_iter()
            .map(|row| row.path)
            .collect();
        assert_eq!(paths, ["a/m/ain.rs", "a/main/x.rs"]);
    }

    #[test]
    fn 子仓库的目录不按忽略变淡_里面的也不() {
        // 根仓库的 .gitignore 忽略了子仓库的目录：照样是子仓库，不算被忽略
        assert_eq!(tree_flags(true, false, true), (true, false));
        // 被忽略的目录里的子仓库
        assert_eq!(tree_flags(true, true, false), (true, false));
        // 子仓库里的东西：上面没有被忽略的，自己不在清单里，不变淡
        assert_eq!(tree_flags(false, false, false), (false, false));
        // 别的被忽略的照旧
        assert_eq!(tree_flags(false, false, true), (false, true));
        assert_eq!(tree_flags(false, true, false), (false, true));
    }

    #[test]
    fn 粘贴进来的_crlf_保存时不会翻倍() {
        // CRLF 文件：编辑器里有粘贴进来的 \r\n，也只写一个 \r
        assert_eq!(
            encode("a\r\nb\nc", Encoding::Utf8, false, true),
            b"a\r\nb\r\nc"
        );
        // LF 文件：粘贴进来的 \r\n 统一成 \n
        assert_eq!(encode("a\r\nb\n", Encoding::Utf8, false, false), b"a\nb\n");
    }

    #[test]
    fn 主机上的文件名变成本机能用的() {
        assert_eq!(local_file_name("报表.xlsx"), "报表.xlsx");
        // 拼到本机路径上会跑出下载目录的
        assert_eq!(local_file_name(r"..\..\evil.exe"), ".._.._evil.exe");
        assert_eq!(local_file_name(r"C:\Windows\x.dll"), "C__Windows_x.dll");
        assert_eq!(local_file_name(".."), "file");
        assert_eq!(local_file_name("."), "file");
        // 建不出来的
        assert_eq!(local_file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(local_file_name("结尾有点. "), "结尾有点");
        assert_eq!(local_file_name("con.txt"), "_con.txt");
        assert_eq!(local_file_name("COM1"), "_COM1");
        assert_eq!(local_file_name("com10.txt"), "com10.txt");
        assert_eq!(local_file_name("console.log"), "console.log");
    }

    #[test]
    fn 按扩展名分类() {
        assert_eq!(classify("a/b/icon.PNG"), Class::Image(ImageFormat::Png));
        assert_eq!(classify("说明.pdf"), Class::Opaque(tr("PDF 文档")));
        assert_eq!(classify("报表.xlsx"), Class::Opaque(tr("Excel 表格")));
        assert_eq!(classify("demo.mp4"), Class::Opaque(tr("视频")));
        // .ts 是 TypeScript，不是视频
        assert_eq!(classify("src/index.ts"), Class::Text);
        // 没有扩展名、隐藏文件：当文字
        assert_eq!(classify("Makefile"), Class::Text);
        assert_eq!(classify(".gitignore"), Class::Text);
        assert_eq!(extension(".gitignore"), "");
        assert_eq!(language("crates/kuaid/src/conn.rs").1, "Rust");
        assert_eq!(language("Makefile").0, "make");
    }

    #[test]
    fn 解码再编码得到原来的字节() {
        let cases: [&[u8]; 6] = [
            b"plain\nlf\n",
            b"crlf\r\nfile\r\nlast",
            // UTF-8 带 BOM
            b"\xEF\xBB\xBFbom\r\n",
            // GBK：“中文”
            b"\xD6\xD0\xCE\xC4\r\nabc\r\n",
            "中文 UTF-8\n".as_bytes(),
            b"",
        ];
        for bytes in cases {
            let decoded = decode(bytes).unwrap();
            assert_eq!(decoded.readonly, None, "{bytes:?}");
            assert!(!decoded.text.contains('\r'));
            let back = encode(&decoded.text, decoded.encoding, decoded.bom, decoded.crlf);
            assert_eq!(back, bytes);
        }
        let gbk = decode(b"\xD6\xD0\xCE\xC4").unwrap();
        assert_eq!(
            (gbk.text.as_str(), gbk.encoding),
            ("中文", Encoding::Gb18030)
        );
        // 有 NUL 的是二进制
        assert!(decode(b"MZ\0\0\x03").is_none());
        // UTF-16 能看不能改
        let utf16 = decode(b"\xFF\xFEa\0b\0").unwrap();
        assert_eq!(utf16.text, "ab");
        assert!(utf16.readonly.is_some());
        // 编不回去的字节：只读
        assert!(decode(b"abc\xFF\xFE\xFDxyz").unwrap().readonly.is_some());
        // 两种换行混着：按多的算
        assert!(!decode(b"a\nb\nc\r\n").unwrap().crlf);
        assert!(decode(b"a\r\nb\r\nc\n").unwrap().crlf);
    }

    #[test]
    fn 猜缩进() {
        let two = indent_of("a:\n  b:\n    c: 1\n  d: 2\n");
        assert_eq!((two.tab_size, two.hard_tabs), (2, false));
        let four = indent_of("fn a() {\n    let x = 1;\n    if x {\n        y();\n    }\n}\n");
        assert_eq!((four.tab_size, four.hard_tabs), (4, false));
        assert!(indent_of("a {\n\tb;\n\tc;\n}\n").hard_tabs);
    }
}
