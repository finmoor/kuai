//! 手机上看文件：会话里写过、提到的文件和网址（kuaid 的 `session.mentions`）、点了链接或长按的路径
//! 指到哪、浏览会话的目录、读文件给查看页。都只读。
//!
//! 读文件一律限定在读取范围里（[`FileRef::root`]，`fs.*` 带 `confine`）：在会话的仓库里的是仓库根，仓库
//! 外的是它所在的仓库（问 `repo.locate`），不在仓库里的是它所在的目录。HTML 里引用的样式、脚本、图片
//! 也只从这个范围里读（见安卓的查看页）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fr_channel::{Channel, Connection};
use fr_core::i18n::tr;
use fr_core::mentions::Act;
use fr_core::protocol::{
    ARCHIVE_TERM, CAP_FS_ROTATE, CAP_SESSION_MENTIONS, FsExpect, FsRotate, FsStat,
};
use fr_core::repo::FilesKind;
use fr_core::term_link::{self, Place, Target, network_path, split_absolute};
use fr_core::textfile::{self, Class};

use crate::app::{Core, CoreError, Inner};
use crate::md::{self, MdAlign, MdBlock};
use crate::offers::RuleLink;
use crate::ssh::runtime;
use crate::tasks::RUN;

/// 文本最多读这么多（超过的只显示开头）
const TEXT_MAX: u64 = fr_core::files::READ_MAX;
/// 图片、网页里的资源最多读这么大
pub const BLOB_MAX: u64 = 32 << 20;
/// 比这长的不当路径
const PATH_MAX: usize = 400;
/// 搜索最多列这么多个
const SEARCH_MAX: usize = 200;
/// 仓库里忽略的文件记这么久（浏览时一层一层点进去不用每次都问）
const IGNORED_KEPT: Duration = Duration::from_secs(30);

fn failed(reason: impl Into<String>) -> CoreError {
    CoreError::Failed {
        reason: reason.into(),
    }
}

/// 一个能读的文件（或目录）：读取范围和相对它的路径（`/` 分隔，空的是范围自己）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FileRef {
    pub root: String,
    pub path: String,
    /// 主机上的完整路径（显示、复制用）
    pub full: String,
}

/// 查看页怎么显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    Html,
    Markdown,
    Image,
    Text,
    /// 手机上不显示（压缩包、PDF、视频、安装包……）
    Other,
}

/// 按扩展名分。
#[uniffi::export]
pub fn file_kind(path: String) -> FileKind {
    kind_of(&path)
}

pub(crate) fn kind_of(path: &str) -> FileKind {
    match textfile::extension(path).as_str() {
        "html" | "htm" | "xhtml" => return FileKind::Html,
        "md" | "markdown" | "mdx" => return FileKind::Markdown,
        _ => {}
    }
    match textfile::classify(path) {
        Class::Text => FileKind::Text,
        Class::Image(_) => FileKind::Image,
        Class::Opaque(_) => FileKind::Other,
    }
}

/// 不显示的文件是哪一类（「PDF 文档」）；认不出是空的。
#[uniffi::export]
pub fn file_label(path: String) -> String {
    match textfile::classify(&path) {
        Class::Opaque(label) => tr(label).to_string(),
        _ => String::new(),
    }
}

/// 网页里的资源、图片交给 WebView 时的类型。
#[uniffi::export]
pub fn mime_of(path: String) -> String {
    let ext = textfile::extension(&path);
    let mime = match ext.as_str() {
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "txt" | "md" | "csv" | "log" => "text/plain",
        "xml" => "application/xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        _ => match textfile::classify(&path) {
            Class::Image(image) => image.mime(),
            Class::Text => "text/plain",
            Class::Opaque(_) => "application/octet-stream",
        },
    };
    mime.to_string()
}

/// 查看页里相对 `dir`（读取范围里的目录，`/` 分隔）写的 `link`（Markdown 里的图片、链接）指到范围里的
/// 哪：`..` 跳出范围、绝对路径、网址是 None。`#`、`?` 后面的去掉。
#[uniffi::export]
pub fn rel_join(dir: String, link: String) -> Option<String> {
    let link = link.split(['#', '?']).next().unwrap_or_default();
    let link = percent_decode(link);
    if link.is_empty()
        || link.starts_with(['/', '\\'])
        || link.contains("://")
        || link.as_bytes().get(1) == Some(&b':')
    {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in link.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 读取范围 `root` 里的 `path`（浏览、Markdown 里的相对链接点到的）。
#[uniffi::export]
pub fn file_at(root: String, path: String) -> FileRef {
    FileRef {
        full: full_of(&root, &path),
        root,
        path,
    }
}

/// 读取范围的名字（浏览页的标题）。
#[uniffi::export]
pub fn root_label(root: String) -> String {
    root_name(&root)
}

/// 读取范围里的相对路径接成完整路径（照范围用的斜杠）。
pub(crate) fn full_of(root: &str, path: &str) -> String {
    if path.is_empty() {
        return root.to_string();
    }
    let sep = if root.contains('\\') { '\\' } else { '/' };
    let path = match sep {
        '\\' => path.replace('/', "\\"),
        _ => path.to_string(),
    };
    format!("{}{sep}{path}", root.trim_end_matches(['/', '\\']))
}

/// 找到的一处：读取范围里的文件（或目录）。
#[derive(Debug, Clone)]
pub(crate) struct Located {
    pub file: FileRef,
    pub dir: bool,
}

/// 路径 `raw`（回复、终端里的写法）指的文件或目录，照电脑版对话页的规则找：从工作目录 `cwd` 算、
/// 从仓库根 `root` 算，`a/`、`b/` 开头的去掉再试。不在是 None。
pub(crate) async fn locate(
    conn: &Arc<Connection>,
    root: &str,
    cwd: &str,
    raw: &str,
) -> Option<Located> {
    if raw.len() > PATH_MAX || network_path(raw) {
        return None;
    }
    let channel = Channel::Remote(conn.clone());
    let home = Some(conn.hello.home.as_str()).filter(|home| !home.is_empty());
    let mut tries: Vec<Place> = Vec::new();
    for path in term_link::alternatives(raw) {
        let places = [
            (!cwd.is_empty())
                .then(|| term_link::resolve_at(root, cwd, home, path))
                .flatten(),
            (!root.is_empty())
                .then(|| term_link::resolve(root, "", path))
                .flatten(),
            // 不知道仓库根（临时会话、归档）：只认绝对路径
            root.is_empty()
                .then(|| split_absolute(path).map(|_| Place::Outside(path.to_string())))
                .flatten(),
        ];
        for place in places.into_iter().flatten() {
            if !tries.contains(&place) {
                tries.push(place);
            }
        }
    }
    for place in tries {
        match place {
            Place::Repo(rel) => {
                let Ok(stat) = channel.fs_stat_confined(root, &rel).await else {
                    continue;
                };
                if stat.exists {
                    return Some(Located {
                        file: FileRef {
                            root: root.to_string(),
                            full: full_of(root, &rel),
                            path: rel,
                        },
                        dir: stat.dir,
                    });
                }
            }
            Place::Outside(path) => {
                if network_path(&path) {
                    continue;
                }
                let Some((base, rel)) = split_absolute(&path) else {
                    continue;
                };
                let Ok(stat) = channel.fs_stat(&base, &rel).await else {
                    continue;
                };
                if !stat.exists {
                    continue;
                }
                return Some(Located {
                    file: scope_of(&channel, &path, stat.dir).await,
                    dir: stat.dir,
                });
            }
        }
    }
    None
}

/// 仓库外的文件（目录）`path` 的读取范围：所在的仓库（问 kuaid），不在仓库里用它所在的目录（目录用
/// 它自己）。
async fn scope_of(channel: &Channel, path: &str, dir: bool) -> FileRef {
    let normal = path.trim_end_matches(['/', '\\']);
    let (parent, name) = match normal.rfind(['/', '\\']) {
        Some(at) => (&normal[..at.max(1)], &normal[at + 1..]),
        None => ("", normal),
    };
    let base = if dir { normal } else { parent };
    let repo = (channel.repo_locate(base).await.ok()).and_then(|found| found.root);
    if let Some(repo) = repo {
        let lower = |text: &str| text.replace('\\', "/").to_lowercase();
        let root = repo.trim_end_matches(['/', '\\']);
        if lower(normal).starts_with(&lower(root)) {
            let rel = normal[root.len()..]
                .trim_start_matches(['/', '\\'])
                .replace('\\', "/");
            return FileRef {
                root: repo.clone(),
                path: rel,
                full: normal.to_string(),
            };
        }
    }
    match dir {
        true => FileRef {
            root: normal.to_string(),
            path: String::new(),
            full: normal.to_string(),
        },
        false => FileRef {
            root: parent.to_string(),
            path: name.to_string(),
            full: normal.to_string(),
        },
    }
}

// ---------- 给界面的 ----------

/// 一个文件现在的情况。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FileStatView {
    pub exists: bool,
    pub dir: bool,
    pub size: u64,
    /// 修改时间（1970 年以来的毫秒数）
    pub mtime: u64,
}

impl From<FsStat> for FileStatView {
    fn from(stat: FsStat) -> Self {
        FileStatView {
            exists: stat.exists,
            dir: stat.dir,
            size: stat.size,
            mtime: stat.mtime,
        }
    }
}

/// 读出来的文字。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TextView {
    pub text: String,
    /// 是二进制：`text` 是空的
    pub binary: bool,
    /// 文件多大
    pub size: u64,
    /// 只读了开头（超过 [`TEXT_MAX`]）
    pub cut: bool,
    pub mtime: u64,
}

/// Markdown 文件：排好的块和原文。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MarkdownView {
    pub blocks: Vec<MdBlock>,
    pub outline: Vec<OutlineRow>,
    pub text: TextView,
}

/// 大纲里的一个标题。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct OutlineRow {
    /// 第几级，1～6
    pub level: u8,
    pub text: String,
    /// 排好的块里的第几个（从 0 起）；网页里的是 0
    pub block: u32,
    /// 网页里标题元素的 `id`；别的是空的
    pub id: String,
}

/// 读出来的字节（图片、网页里的资源）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BlobView {
    pub bytes: Vec<u8>,
    pub size: u64,
    pub mtime: u64,
    /// 比上限大，没读
    pub too_big: bool,
}

/// 图片转方向存回去的结果。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct RotatedView {
    /// 看过以后文件被改了、删了：没存
    pub conflict: bool,
    /// 文件现在的样子，接着转时传它
    pub size: u64,
    pub mtime: u64,
}

/// 不能直接显示的文件由主机上的插件转出来的样子（[`fr_core::preview`]）。`cut`：没给全的说明，给全了是
/// 空的。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PreviewView {
    /// 没有插件能转这种文件
    None,
    /// 转不了，给人看的原因（坏了、太大、加了密）
    Refused {
        why: String,
    },
    Markdown {
        blocks: Vec<MdBlock>,
        outline: Vec<OutlineRow>,
        cut: String,
    },
    Text {
        text: String,
        cut: String,
    },
    /// 一份网页：放在不联网、不跑脚本的框里
    Html {
        text: String,
        outline: Vec<OutlineRow>,
        cut: String,
    },
    Sheets {
        sheets: Vec<SheetView>,
        cut: String,
    },
}

/// 一张工作表。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SheetView {
    pub name: String,
    /// 头一行是列名：滚动时留在列号下面
    pub head: bool,
    /// 各格显示的字；有 `look` 时是套好数字格式的
    pub rows: Vec<Vec<String>>,
    pub columns: Vec<SheetColumn>,
    /// 没给全的说明（几行、几列），给全了是空的
    pub cut: String,
    /// 表尾写的一行，给全了是空的
    pub tail: String,
    /// 在文件里的样子；没有是 null
    pub look: Option<SheetLook>,
}

/// 一张表在文件里的样子（[`fr_core::preview::Look`]）。行、列从 0 起。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SheetLook {
    /// 要画几行：比 `rows` 多的是只有底色、合并进来的。几列看 `columns`
    pub height: u32,
    pub styles: Vec<CellLook>,
    /// 各格用 `styles` 里的第几个，从 1 起；0 是都照默认。末尾没有的不写
    pub cells: Vec<Vec<u16>>,
    pub merges: Vec<CellMerge>,
    /// 各列多宽、各行多高（像素）；0 是没定
    pub widths: Vec<u16>,
    pub heights: Vec<u16>,
    pub hidden_rows: Vec<u32>,
    pub hidden_cols: Vec<u32>,
    /// 冻结前几行、前几列
    pub freeze_rows: u32,
    pub freeze_cols: u32,
    /// 这张表是隐藏的
    pub hidden: bool,
}

/// 格子的样式（[`fr_core::preview::CellStyle`]）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CellLook {
    /// 没写的靠左
    pub align: Option<MdAlign>,
    /// 没写的靠下
    pub valign: Option<CellValign>,
    pub wrap: bool,
    /// 缩进几级
    pub indent: u8,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 字号是默认的百分之几；0 是一样大
    pub size: u16,
    /// 字色、底色，`#rrggbb`；空的是没写。有底色、没写字色的画黑字
    pub color: String,
    pub fill: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CellValign {
    Top,
    Middle,
}

/// 一块合并的格子：左上角在哪、占几行几列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CellMerge {
    pub row: u32,
    pub col: u32,
    pub rows: u32,
    pub cols: u32,
}

/// 表格的一列：名字（A、B……）和最宽的那格的字（量列宽用）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SheetColumn {
    pub name: String,
    pub widest: String,
}

fn sheet_look(look: &fr_core::preview::Look, height: usize) -> SheetLook {
    use fr_core::preview::{Align, Valign};
    let style = |one: &fr_core::preview::CellStyle| CellLook {
        align: one.align.map(|align| match align {
            Align::Left => MdAlign::Left,
            Align::Center => MdAlign::Center,
            Align::Right => MdAlign::Right,
        }),
        valign: one.valign.map(|align| match align {
            Valign::Top => CellValign::Top,
            Valign::Middle => CellValign::Middle,
        }),
        wrap: one.wrap,
        indent: one.indent,
        bold: one.bold,
        italic: one.italic,
        underline: one.underline,
        strike: one.strike,
        size: one.size,
        color: one.color.clone(),
        fill: one.fill.clone(),
    };
    SheetLook {
        height: height as u32,
        styles: look.styles.iter().map(style).collect(),
        cells: look.cells.clone(),
        merges: (look.merges.iter())
            .map(|one| CellMerge {
                row: one.row,
                col: one.col,
                rows: one.rows,
                cols: one.cols,
            })
            .collect(),
        widths: look.widths.clone(),
        heights: look.heights.clone(),
        hidden_rows: look.hidden_rows.clone(),
        hidden_cols: look.hidden_cols.clone(),
        freeze_rows: look.freeze_rows,
        freeze_cols: look.freeze_cols,
        hidden: look.hidden,
    }
}

pub(crate) fn sheet_view(mut sheet: fr_core::preview::Sheet) -> SheetView {
    let look = sheet
        .look
        .as_ref()
        .map(|look| sheet_look(look, sheet.size().0));
    SheetView {
        columns: (sheet.columns().into_iter())
            .map(|column| SheetColumn {
                name: column.name,
                widest: column.widest,
            })
            .collect(),
        cut: match sheet.more > 0 || sheet.more_cols > 0 {
            true => sheet.note(),
            false => String::new(),
        },
        tail: sheet.tail(),
        head: sheet.head,
        look,
        rows: shown(&mut sheet),
        name: sheet.name,
    }
}

/// 各格显示的字。
fn shown(sheet: &mut fr_core::preview::Sheet) -> Vec<Vec<String>> {
    let mut rows = std::mem::take(&mut sheet.rows);
    let shown = sheet.look.take().map(|look| look.shown).unwrap_or_default();
    for (row, shown) in rows.iter_mut().zip(shown) {
        for (cell, shown) in row.iter_mut().zip(shown) {
            if let Some(shown) = shown {
                *cell = shown;
            }
        }
    }
    rows
}

/// 排好的块里的标题。
fn outline_of(blocks: &[MdBlock]) -> Vec<OutlineRow> {
    (blocks.iter().enumerate())
        .filter(|(_, block)| block.kind == md::MdKind::Heading)
        .map(|(at, block)| {
            let text: String = block.spans.iter().map(|span| span.text.as_str()).collect();
            OutlineRow {
                level: block.level,
                text: fr_core::outline::one_line(&text),
                block: at as u32,
                id: String::new(),
            }
        })
        .filter(|row| !row.text.is_empty())
        .collect()
}

/// 一份 Markdown 文件排成块：开头的 front matter 排成代码块（照正文排会多出一个假的标题）。
fn document(text: &str) -> Vec<MdBlock> {
    let (front, body) = fr_core::outline::split_front(text);
    let mut blocks = md::parse(body);
    if !front.is_empty() {
        blocks.insert(0, md::front(front));
    }
    blocks
}

pub(crate) fn preview_view(preview: fr_core::preview::Preview) -> PreviewView {
    use fr_core::preview::Format;
    let cut = match preview.cut {
        true => preview.note(),
        false => String::new(),
    };
    match preview.format {
        Format::Markdown => {
            let blocks = md::parse(&preview.text);
            PreviewView::Markdown {
                outline: outline_of(&blocks),
                blocks,
                cut,
            }
        }
        Format::Text => PreviewView::Text {
            text: preview.text,
            cut,
        },
        Format::Html => PreviewView::Html {
            text: preview.text,
            outline: (preview.outline.into_iter())
                .map(|one| OutlineRow {
                    level: one.level,
                    text: one.text,
                    block: 0,
                    id: one.id,
                })
                .collect(),
            cut,
        },
        Format::Sheets => PreviewView::Sheets {
            sheets: preview.sheets.into_iter().map(sheet_view).collect(),
            cut,
        },
    }
}

/// 主机上的插件怎么打开一个文件。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum OpenKind {
    /// 没有插件认
    #[default]
    Plain,
    /// 当目录打开（压缩包）
    Folder,
    /// 转出来看
    Preview,
}

/// 一个文件由谁打开（同 [`fr_core::offers::OpenedBy`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct OpenedView {
    pub kind: OpenKind,
    /// `插件/编号`
    pub key: String,
    /// 能当文字打开的也先看预览
    pub first: bool,
    /// 认的是哪个后缀
    pub extension: String,
    /// 能打开它的几个，不止一个的能换
    pub choices: Vec<OpenerChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenerChoice {
    pub key: String,
    pub label: String,
}

fn opened_view(by: fr_core::offers::OpenedBy) -> OpenedView {
    OpenedView {
        kind: match by.kind.as_str() {
            "files" => OpenKind::Folder,
            "preview" => OpenKind::Preview,
            _ => OpenKind::Plain,
        },
        key: by.key,
        first: by.first,
        extension: by.extension,
        choices: (by.choices.into_iter())
            .map(|one| OpenerChoice {
                key: one.key,
                label: one.label,
            })
            .collect(),
    }
}

/// 名字的后缀在 `ends` 里（主机上当目录打开的那些）。
fn foldered(ends: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    (ends.iter()).any(|end| {
        name.strip_suffix(end.as_str())
            .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
    })
}

/// 源文件那一面的大纲：`block` 是在第几行（从 0 起，照整个文件数）。
#[uniffi::export]
pub fn source_outline(text: String) -> Vec<OutlineRow> {
    let (front, body) = fr_core::outline::split_front(&text);
    let above = front.matches('\n').count() as u32;
    (fr_core::outline::of(body).into_iter())
        .map(|one| OutlineRow {
            level: one.level,
            text: one.text,
            block: above + one.line.saturating_sub(1),
            id: String::new(),
        })
        .collect()
}

/// 表格里没有底色的字在界面上看得清的颜色（[`fr_core::preview::readable`]）。
#[uniffi::export]
pub fn readable_color(color: String, back: String, front: String) -> String {
    fr_core::preview::readable(&color, &back, &front)
}

/// 图片转了方向能不能存回文件：能的是空的，不能的是给人看的原因。`bytes` 是文件的内容。
#[uniffi::export]
pub fn image_unsavable(bytes: Vec<u8>) -> String {
    fr_core::rotate::savable(&bytes).err().unwrap_or_default()
}

/// 是 PDF 文件（照扩展名）。
#[uniffi::export]
pub fn is_pdf(path: String) -> bool {
    textfile::is_pdf(&path)
}

/// 格子里是一个数（靠右画）。
#[uniffi::export]
pub fn cell_is_number(text: String) -> bool {
    fr_core::preview::is_number(&text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MentionAct {
    Write,
    Edit,
    Mention,
}

impl From<Act> for MentionAct {
    fn from(act: Act) -> Self {
        match act {
            Act::Write => MentionAct::Write,
            Act::Edit => MentionAct::Edit,
            Act::Mention => MentionAct::Mention,
        }
    }
}

/// 「文件和网址」里的一个文件。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MentionRow {
    pub file: FileRef,
    pub name: String,
    /// 所在的目录：会话所在仓库里的相对仓库根写，别处的写完整路径
    pub place: String,
    pub act: MentionAct,
    /// 最后一次出现的时刻（主机的钟，1970 年以来的毫秒数）
    pub at: u64,
    pub kind: FileKind,
}

/// 「文件和网址」里的一个网址。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UrlRow {
    pub url: String,
    /// 显示的写法：去掉 `https://`
    pub shown: String,
    pub at: u64,
    /// 主机上的本机地址（localhost）：经主机转发，在 Kuai 里打开
    pub local: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MentionsView {
    pub files: Vec<MentionRow>,
    pub urls: Vec<UrlRow>,
}

/// 浏览从哪开始：读取范围（仓库根，或会话的目录）、范围的名字、会话所在的那一层（相对范围）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BrowseStart {
    pub root: String,
    pub name: String,
    pub dir: String,
}

/// 目录里的一项。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DirRow {
    pub name: String,
    pub dir: bool,
    /// 文件，点了当目录打开（压缩包）
    pub pack: bool,
    pub size: u64,
    pub mtime: u64,
    /// 被 `.gitignore` 忽略
    pub ignored: bool,
    /// 目录里有几项（不知道是 -1）
    pub count: i32,
}

/// 搜到的一个。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FoundRow {
    /// 相对读取范围
    pub path: String,
    pub name: String,
    /// 所在的目录（相对范围；空的是范围自己）
    pub dir: String,
    pub is_dir: bool,
    /// 文件，点了当目录打开（压缩包）
    pub pack: bool,
}

/// 点了链接、长按的路径指到哪。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum LinkTarget {
    File {
        file: FileRef,
    },
    Dir {
        file: FileRef,
    },
    /// 网址：`local` 是主机上的本机地址
    Url {
        url: String,
        local: bool,
    },
    /// 插件认的，点了交给插件（[`Core::open_rule`]）
    Rule {
        rule: RuleLink,
    },
    /// 主机上没有
    Missing {
        shown: String,
    },
}

/// 网址显示的写法。
fn shown_url(url: &str) -> String {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .to_string()
}

fn url_target(url: &str) -> LinkTarget {
    LinkTarget::Url {
        url: url.to_string(),
        local: term_link::loopback(url).is_some(),
    }
}

/// 记着的忽略清单：（主机、读取范围）→（什么时候问的、清单）。
type IgnoredCache = Mutex<HashMap<(String, String), (Instant, Arc<Vec<String>>)>>;

/// 仓库里被忽略的（`repo.files` 的 `ignored`，目录末尾带 `/`），记一会儿。
fn ignored_cache() -> &'static IgnoredCache {
    static CACHE: OnceLock<IgnoredCache> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

async fn ignored_of(conn: &Arc<Connection>, host: &str, root: &str) -> Arc<Vec<String>> {
    let key = (host.to_string(), root.to_string());
    if let Some((at, list)) = ignored_cache().lock().unwrap().get(&key)
        && at.elapsed() < IGNORED_KEPT
    {
        return list.clone();
    }
    let channel = Channel::Remote(conn.clone());
    let list = Arc::new(
        channel
            .repo_files(root, FilesKind::Ignored)
            .await
            .unwrap_or_default(),
    );
    (ignored_cache().lock().unwrap()).insert(key, (Instant::now(), list.clone()));
    list
}

/// `path`（相对仓库根）被忽略：自己在清单里，或者在清单里某个目录下面。
fn is_ignored(list: &[String], path: &str, dir: bool) -> bool {
    let probe = match dir {
        true => format!("{path}/"),
        false => path.to_string(),
    };
    list.iter()
        .any(|item| *item == probe || (item.ends_with('/') && probe.starts_with(item.as_str())))
}

#[uniffi::export]
impl Core {
    /// 这台主机能列会话里的文件（kuaid 够新）。
    pub fn can_view_files(&self, host: String) -> bool {
        self.inner
            .conn_of(&host)
            .is_some_and(|conn| conn.can(CAP_SESSION_MENTIONS))
    }

    /// 会话里写过、提到的文件和网址（主机上确实在的，新的在前）。要等一会儿：在后台线程上调。
    pub fn session_mentions(
        &self,
        host: String,
        session: String,
    ) -> Result<MentionsView, CoreError> {
        let conn = self.live(&host)?;
        if !conn.can(CAP_SESSION_MENTIONS) {
            return Err(failed(tr("主机 kuaid 版本过旧。请更新 kuaid。")));
        }
        let found = runtime().block_on(conn.session_mentions(&session))?;
        let (home, _) = self.inner.session_dirs(&host, &session);
        let files = found
            .files
            .into_iter()
            .map(|file| {
                let (dir, name) = match file.path.rfind('/') {
                    Some(at) => (file.path[..at].to_string(), file.path[at + 1..].to_string()),
                    None => (String::new(), file.path.clone()),
                };
                let place = place_of(&home, &file.root, &dir, &file.full);
                MentionRow {
                    kind: kind_of(&name),
                    name,
                    place,
                    act: file.act.into(),
                    at: file.at,
                    file: FileRef {
                        root: file.root,
                        path: file.path,
                        full: file.full,
                    },
                }
            })
            .collect();
        let urls = found
            .urls
            .into_iter()
            .map(|url| UrlRow {
                shown: shown_url(&url.url),
                local: term_link::loopback(&url.url).is_some(),
                at: url.at,
                url: url.url,
            })
            .collect();
        Ok(MentionsView { files, urls })
    }

    /// 浏览会话的目录从哪开始。
    pub fn browse_start(&self, host: String, session: String) -> Result<BrowseStart, CoreError> {
        let (root, cwd) = self.inner.session_dirs(&host, &session);
        if root.is_empty() {
            return Err(failed(tr("未找到会话所在的目录")));
        }
        let dir = match term_link::resolve(&root, "", &cwd) {
            Some(Place::Repo(rel)) if !cwd.is_empty() => rel,
            _ => String::new(),
        };
        Ok(BrowseStart {
            name: root_name(&root),
            root,
            dir,
        })
    }

    /// 读取范围 `root` 里 `dir` 这一层：目录在前，按名字排；带上是不是被忽略。
    pub fn list_dir(
        &self,
        host: String,
        root: String,
        dir: String,
    ) -> Result<Vec<DirRow>, CoreError> {
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn.clone());
        let (entries, ignored) = runtime().block_on(async {
            let entries = channel.fs_list_confined(&root, &dir).await;
            let ignored = ignored_of(&conn, &host, &root).await;
            (entries, ignored)
        });
        let ends = fr_core::offers::folders(&conn.hello.machine);
        let mut rows: Vec<DirRow> = entries?
            .into_iter()
            .map(|entry| {
                let path = match dir.is_empty() {
                    true => entry.name.clone(),
                    false => format!("{dir}/{}", entry.name),
                };
                DirRow {
                    ignored: is_ignored(&ignored, &path, entry.dir),
                    pack: !entry.dir && foldered(&ends, &entry.name),
                    name: entry.name,
                    dir: entry.dir,
                    size: entry.size,
                    mtime: entry.mtime,
                    count: -1,
                }
            })
            .collect();
        rows.sort_by(|a, b| {
            (b.dir.cmp(&a.dir)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(rows)
    }

    /// 按名称搜读取范围里的文件（仓库里的照 `git ls-files`，被忽略的只在 `ignored` 时算；不在仓库里的
    /// 往下走几层）。照过滤框的规则排（[`textfile::filter_paths`]），最多 [`SEARCH_MAX`] 个。
    pub fn search_files(
        &self,
        host: String,
        root: String,
        query: String,
        ignored: bool,
    ) -> Result<Vec<FoundRow>, CoreError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn.clone());
        let files: Vec<String> = runtime().block_on(async {
            let mut files = channel.repo_files(&root, FilesKind::All).await?;
            if ignored {
                let extra = ignored_of(&conn, &host, &root).await;
                files.extend(extra.iter().cloned());
            }
            anyhow::Ok(files)
        })?;
        let ends = fr_core::offers::folders(&conn.hello.machine);
        let found = textfile::filter_paths(files.iter().map(String::as_str), &query);
        Ok(found
            .into_iter()
            .take(SEARCH_MAX)
            .map(|path| {
                let is_dir = path.ends_with('/');
                let path = path.trim_end_matches('/');
                let (dir, name) = match path.rfind('/') {
                    Some(at) => (&path[..at], &path[at + 1..]),
                    None => ("", path),
                };
                FoundRow {
                    path: path.to_string(),
                    name: name.to_string(),
                    dir: dir.to_string(),
                    pack: !is_dir && foldered(&ends, name),
                    is_dir,
                }
            })
            .collect())
    }

    /// 文件现在的情况（看主机上改了没有）。
    pub fn stat_file(
        &self,
        host: String,
        root: String,
        path: String,
    ) -> Result<FileStatView, CoreError> {
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn);
        Ok(runtime()
            .block_on(channel.fs_stat_confined(&root, &path))?
            .into())
    }

    /// 读文字：认编码（UTF-8、GB18030、UTF-16）；太大的只读开头。
    pub fn read_text(
        &self,
        host: String,
        root: String,
        path: String,
    ) -> Result<TextView, CoreError> {
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn);
        let (stat, bytes) =
            runtime().block_on(channel.fs_read_confined(&root, &path, 0, TEXT_MAX, None))?;
        if !stat.exists {
            return Err(failed(tr("未找到文件")));
        }
        let cut = stat.size > bytes.len() as u64;
        // 截在多字节字的中间：去掉最后半个字
        let decoded = match cut {
            true => textfile::decode(trim_partial(&bytes)),
            false => textfile::decode(&bytes),
        };
        Ok(match decoded {
            Some(decoded) => TextView {
                text: decoded.text,
                binary: false,
                size: stat.size,
                cut,
                mtime: stat.mtime,
            },
            None => TextView {
                text: String::new(),
                binary: true,
                size: stat.size,
                cut,
                mtime: stat.mtime,
            },
        })
    }

    /// 读 Markdown：排好的块（照对话里的排法）和原文。
    pub fn read_markdown(
        &self,
        host: String,
        root: String,
        path: String,
    ) -> Result<MarkdownView, CoreError> {
        let text = self.read_text(host, root, path)?;
        let blocks = document(&text.text);
        Ok(MarkdownView {
            outline: outline_of(&blocks),
            blocks,
            text,
        })
    }

    /// 主机上的插件怎么打开 `path`（照名字，不看在不在）；断着的照上次连着时的。
    pub fn opened_by(&self, host: String, path: String) -> OpenedView {
        (self.inner)
            .read_board(&host, |board| {
                fr_core::offers::opened_by(board.machine(), &path)
            })
            .map(opened_view)
            .unwrap_or_default()
    }

    /// `file` 在压缩包这样当目录打开的里面：主机上没有这么个文件，插件的命令用不了。
    pub fn in_pack(&self, host: String, file: FileRef) -> bool {
        let packs = (self.inner)
            .read_board(&host, |board| fr_core::offers::folders(board.machine()))
            .unwrap_or_default();
        inside_pack(&packs, &file.root, &file.path)
    }

    /// 后缀是 `extension` 的文件以后由 `choice`（`插件/编号`）打开，记在主机上。
    pub fn set_opener(
        &self,
        host: String,
        extension: String,
        choice: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        let opener = fr_core::plugins::Opener {
            extension,
            offer: choice,
        };
        Ok(runtime().block_on(conn.set_opener(&opener))?)
    }

    /// 不能直接显示的文件：主机上有插件能转就转出来。要等一会儿：在后台线程上调。`rich`：照原样画，Word
    /// 转成网页、表格带 `look`；旧主机照旧转。
    #[uniffi::method(default(rich = false))]
    pub fn read_preview(
        &self,
        host: String,
        root: String,
        path: String,
        rich: bool,
    ) -> Result<PreviewView, CoreError> {
        use fr_core::preview::{Accept, Refusal};
        let conn = self.live(&host)?;
        if !fr_core::offers::previewable(&conn.hello.machine, &path) {
            return Ok(PreviewView::None);
        }
        let channel = Channel::Remote(conn);
        let accept: &[Accept] = match rich {
            true => &[Accept::Html, Accept::Look],
            false => &[],
        };
        match runtime().block_on(channel.fs_preview_as(&root, &path, true, accept)) {
            Ok(preview) => Ok(preview_view(preview)),
            Err(err) => match Refusal::of(&err) {
                Refusal::None => Ok(PreviewView::None),
                Refusal::Why(why) => Ok(PreviewView::Refused { why }),
                Refusal::Failed(_) => Err(err.into()),
            },
        }
    }

    /// 读整个文件（图片、网页里的资源）：比 `max` 大的不读（`too_big`）。
    pub fn read_blob(
        &self,
        host: String,
        root: String,
        path: String,
        max: u64,
    ) -> Result<BlobView, CoreError> {
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn);
        let limit = max.min(BLOB_MAX);
        let (stat, bytes) = runtime().block_on(channel.fs_open_confined(&root, &path, limit))?;
        if !stat.exists {
            return Err(failed(tr("未找到文件")));
        }
        Ok(BlobView {
            too_big: stat.size > limit,
            bytes,
            size: stat.size,
            mtime: stat.mtime,
        })
    }

    /// 主机、位置允许图片转了方向存回去；这张图行不行再看 [`image_unsavable`]。旧主机、压缩包里的不行。
    pub fn can_rotate(&self, host: String, file: FileRef) -> bool {
        let able = self.live(&host).is_ok_and(|conn| conn.can(CAP_FS_ROTATE));
        able && !self.in_pack(host, file)
    }

    /// 图片顺时针转 `turns` 个 90°（1～3）存回去。`size`、`mtime` 是看的时候的（[`BlobView`]），和主机上的
    /// 对不上就不存。
    pub fn rotate_image(
        &self,
        host: String,
        root: String,
        path: String,
        turns: u8,
        size: u64,
        mtime: u64,
    ) -> Result<RotatedView, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let done = runtime().block_on(channel.fs_rotate(FsRotate {
            repo: root,
            path,
            turns,
            expect: FsExpect {
                mtime,
                size,
                sum: 0,
            },
            confine: true,
        }))?;
        Ok(RotatedView {
            conflict: done.conflict,
            size: done.stat.size,
            mtime: done.stat.mtime,
        })
    }

    /// 把文件存到手机上的 `dest`（分享用）。
    pub fn save_file(
        &self,
        host: String,
        root: String,
        path: String,
        dest: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        let channel = Channel::Remote(conn);
        let mut file = std::fs::File::create(&dest).map_err(|err| failed(err.to_string()))?;
        let mut offset = 0u64;
        loop {
            let (stat, bytes) = runtime().block_on(channel.fs_read_confined(
                &root,
                &path,
                offset,
                fr_core::files::READ_MAX,
                None,
            ))?;
            if !stat.exists {
                return Err(failed(tr("未找到文件")));
            }
            if bytes.is_empty() {
                break;
            }
            std::io::Write::write_all(&mut file, &bytes).map_err(|err| failed(err.to_string()))?;
            offset += bytes.len() as u64;
            if offset >= stat.size {
                break;
            }
        }
        Ok(())
    }

    /// 对话里点的链接（改写出来的 `kuai:` 地址，或回复里自己写的 Markdown 链接）指到哪。路径要问主机：
    /// 在后台线程上调。
    pub fn resolve_link(
        &self,
        host: String,
        session: String,
        url: String,
    ) -> Result<LinkTarget, CoreError> {
        match fr_core::md_link::clicked(&url) {
            Some((_, Target::Url(url))) => Ok(url_target(&url)),
            Some((shown, Target::Path { path, .. })) => {
                self.resolve_path(&host, &session, &path, shown)
            }
            Some((_, Target::Rule { url: Some(url), .. })) => Ok(url_target(&url)),
            Some((shown, Target::Rule { link, .. })) => {
                let conn = self.live(&host)?;
                Ok(LinkTarget::Rule {
                    rule: RuleLink::new(&conn.hello.machine, shown, link),
                })
            }
            None => Ok(url_target(url.trim())),
        }
    }

    /// 回复、步骤、终端里写的路径（或网址）`raw` 指到哪。路径要问主机：在后台线程上调。
    pub fn resolve_text(
        &self,
        host: String,
        session: String,
        raw: String,
    ) -> Result<LinkTarget, CoreError> {
        let raw = raw.trim();
        if raw.starts_with("http://") || raw.starts_with("https://") {
            return Ok(url_target(raw));
        }
        self.resolve_path(&host, &session, raw, raw.to_string())
    }
}

/// 当目录打开的后缀是 `packs` 时，`root` 里的 `path` 在不在这样的文件里面。
fn inside_pack(packs: &[String], root: &str, path: &str) -> bool {
    let mut ups: Vec<&str> = path.split('/').collect();
    ups.pop();
    ups.push(root.rsplit(['/', '\\']).next().unwrap_or(root));
    ups.iter().any(|name| foldered(packs, name))
}

impl Inner {
    /// 会话的仓库根（或临时会话的目录）和工作目录：开着的对话用程序报的（切了工作树的用那个），
    /// 别的用会话列表里的。只看的记录（[`crate::offers::recorded`]）照归档、运行记着的。
    pub(crate) fn session_dirs(&self, host: &str, session: &str) -> (String, String) {
        if let Some(dir) = session.strip_prefix(crate::offers::DIR) {
            return (dir.to_string(), dir.to_string());
        }
        let listed = self
            .read_board(host, |board| {
                if let Some(id) = session.strip_prefix(ARCHIVE_TERM) {
                    return (board.archive(id))
                        .map(|info| (crate::app::root_of(&info.key), info.cwd.clone()));
                }
                if let Some(id) = session.strip_prefix(RUN) {
                    return board.task_run(id).map(|run| board.run_dirs(run));
                }
                (board.info(session)).map(|info| (crate::app::root_of(&info.key), info.cwd.clone()))
            })
            .flatten();
        let (root, cwd) = listed.unwrap_or_default();
        let cwd = self.chat_cwd(host, session).unwrap_or(cwd);
        (root, cwd)
    }
}

impl Core {
    fn resolve_path(
        &self,
        host: &str,
        session: &str,
        path: &str,
        shown: String,
    ) -> Result<LinkTarget, CoreError> {
        let conn = self.live(host)?;
        let (root, cwd) = self.inner.session_dirs(host, session);
        let found = runtime().block_on(locate(&conn, &root, &cwd, path));
        Ok(match found {
            Some(Located { file, dir: true }) => LinkTarget::Dir { file },
            Some(Located { file, dir: false }) => LinkTarget::File { file },
            None => LinkTarget::Missing { shown },
        })
    }
}

/// 「文件和网址」里写的所在目录：会话所在的仓库（目录）里的写相对它的（在它最上面一层的写它的名字），
/// 别处的写完整路径。
fn place_of(home: &str, root: &str, dir: &str, full: &str) -> String {
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        // Windows 主机不分大小写
        match path.as_bytes().get(1) {
            Some(b':') => path.to_lowercase(),
            _ => path.to_string(),
        }
    };
    if !home.is_empty() && norm(home) == norm(root) {
        return match dir.is_empty() {
            true => root_name(root),
            false => dir.to_string(),
        };
    }
    match full.rfind(['/', '\\']) {
        // 在根目录下：`/`、`C:\`
        Some(at) if at == 0 || (at == 2 && full.as_bytes()[1] == b':') => full[..=at].to_string(),
        Some(at) => full[..at].to_string(),
        None => full.to_string(),
    }
}

/// 读取范围的名字：最后一段（`C:\work\kuai` → `kuai`），根目录照写。
fn root_name(root: &str) -> String {
    let trimmed = root.trim_end_matches(['/', '\\']);
    match trimmed.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => root.to_string(),
    }
}

/// 截在多字节字中间的 UTF-8：去掉最后不完整的那个字。
fn trim_partial(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes,
        Err(err) if err.error_len().is_none() => &bytes[..err.valid_up_to()],
        Err(_) => bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 所在目录_会话仓库里的写相对的_别处写完整路径() {
        use super::place_of;
        assert_eq!(
            place_of(
                "C:\\w\\kuai",
                "c:/w/kuai/",
                "docs",
                "C:\\w\\kuai\\docs\\a.md"
            ),
            "docs"
        );
        assert_eq!(place_of("/w/kuai", "/w/kuai", "", "/w/kuai/a.md"), "kuai");
        assert_eq!(
            place_of("/w/kuai", "/w/other", "src", "/w/other/src/a.rs"),
            "/w/other/src"
        );
        assert_eq!(place_of("/w/kuai", "/tmp", "", "/tmp/a.log"), "/tmp");
        assert_eq!(place_of("/w/kuai", "/", "", "/a.log"), "/");
        assert_eq!(place_of("", "C:\\", "", "C:\\a.log"), "C:\\");
    }

    #[test]
    fn 当目录打开的照后缀认() {
        let ends = ["zip".to_string(), "tar.gz".to_string()];
        for name in ["a.zip", "发布包.ZIP", "x.tar.gz"] {
            assert!(foldered(&ends, name), "{name}");
        }
        for name in ["zip", ".zip", "a.gz", "a.zipx", "azip"] {
            assert!(!foldered(&ends, name), "{name}");
        }
    }

    #[test]
    fn 相对路径接到范围里() {
        assert_eq!(
            rel_join("docs/design".into(), "shots/a.png".into()),
            Some("docs/design/shots/a.png".into())
        );
        assert_eq!(
            rel_join("docs/design".into(), "../spec%20v2.md#top".into()),
            Some("docs/spec v2.md".into())
        );
        assert_eq!(rel_join("".into(), "../x.md".into()), None);
        assert_eq!(rel_join("docs".into(), "/etc/passwd".into()), None);
        assert_eq!(rel_join("docs".into(), "https://x.dev/a.png".into()), None);
        assert_eq!(rel_join("docs".into(), "C:/a.png".into()), None);
    }

    #[test]
    fn 预览_没给全的才写说明() {
        use fr_core::preview::{Format, Preview, Sheet};
        let sheet = |more| Sheet {
            rows: vec![vec!["名称".into(), "1".into()]],
            more,
            ..Sheet::default()
        };
        let book = Preview {
            format: Format::Sheets,
            sheets: vec![sheet(0), sheet(5)],
            cut: true,
            plain: true,
            ..Preview::default()
        };
        let PreviewView::Sheets { sheets, cut } = preview_view(book) else {
            panic!("不是表格");
        };
        assert_eq!(cut, "");
        assert_eq!((sheets[0].cut.as_str(), sheets[0].tail.as_str()), ("", ""));
        assert!(!sheets[1].cut.is_empty() && !sheets[1].tail.is_empty());
        assert_eq!(sheets[1].columns[0].widest, "名称");
        let doc = Preview {
            format: Format::Markdown,
            text: "# 标题".into(),
            plain: true,
            ..Preview::default()
        };
        assert!(
            matches!(preview_view(doc), PreviewView::Markdown { blocks, outline, cut }
            if blocks.len() == 1 && outline[0].text == "标题" && cut.is_empty())
        );
    }

    #[test]
    fn 大纲说得出是第几块_front_matter_排成代码块() {
        let text = "---\ntitle: x\n---\n说明\n\n# 一 *二*\n\n- 项\n\n  ## 三\n\n#\n\n> 四\n> ---\n";
        let blocks = document(text);
        assert_eq!(
            (blocks[0].code.as_str(), blocks[0].marker.as_str()),
            ("title: x", "yaml")
        );
        let outline = outline_of(&blocks);
        let rows: Vec<_> = (outline.iter())
            .map(|row| (row.level, row.text.as_str()))
            .collect();
        assert_eq!(rows, [(1, "一 二"), (2, "三"), (2, "四")]);
        for row in &outline {
            assert_eq!(blocks[row.block as usize].level, row.level);
        }
        // 和共用的那份一样
        let shared: Vec<_> = (fr_core::outline::of(text).into_iter())
            .map(|one| (one.level, one.text))
            .collect();
        let own: Vec<_> = outline
            .into_iter()
            .map(|row| (row.level, row.text))
            .collect();
        assert_eq!(own, shared);
    }

    #[test]
    fn 表格带样子的_格子里是套好格式的字() {
        use fr_core::preview::{Align, CellStyle, Look, Merge, Sheet};
        let sheet = Sheet {
            rows: vec![vec!["合计".into(), "0.5".into()]],
            look: Some(Box::new(Look {
                styles: vec![CellStyle {
                    align: Some(Align::Right),
                    fill: "#fbe3e1".into(),
                    ..CellStyle::default()
                }],
                cells: vec![vec![0, 1]],
                shown: vec![vec![None, Some("50%".into())]],
                merges: vec![Merge {
                    row: 0,
                    col: 0,
                    rows: 3,
                    cols: 1,
                }],
                ..Look::default()
            })),
            ..Sheet::default()
        };
        let view = sheet_view(sheet);
        let look = view.look.unwrap();
        assert_eq!(view.rows, [["合计", "50%"]]);
        assert_eq!(view.columns[1].widest, "50%");
        assert_eq!(
            (look.height, look.styles[0].align),
            (3, Some(MdAlign::Right))
        );
        assert!(sheet_view(Sheet::default()).look.is_none());
    }

    #[test]
    fn 分类和类型() {
        assert_eq!(kind_of("a/b.html"), FileKind::Html);
        assert_eq!(kind_of("README.md"), FileKind::Markdown);
        assert_eq!(kind_of("x.png"), FileKind::Image);
        assert_eq!(kind_of("src/main.rs"), FileKind::Text);
        assert_eq!(kind_of("kuai.apk"), FileKind::Other);
        assert_eq!(mime_of("v2.css".into()), "text/css");
        assert_eq!(mime_of("a.svg".into()), "image/svg+xml");
    }

    #[test]
    fn 被忽略的() {
        let list = vec!["target/".to_string(), "a/.env".to_string()];
        assert!(is_ignored(&list, "target", true));
        assert!(is_ignored(&list, "target/debug/x.exe", false));
        assert!(is_ignored(&list, "a/.env", false));
        assert!(!is_ignored(&list, "a", true));
        assert!(!is_ignored(&list, "targets.md", false));
    }

    #[test]
    fn 在压缩包里面() {
        let packs = ["zip".to_string(), "tar.gz".to_string()];
        let at = |root, path| inside_pack(&packs, root, path);
        assert!(at("/work", "dist/a.zip/readme.md"));
        assert!(at("C:\\work\\a.tar.gz", "readme.md"));
        // 压缩包自己在外面
        assert!(!at("/work", "dist/a.zip"));
        assert!(!at("/work", "zip/readme.md"));
    }

    #[test]
    fn 完整路径_范围名字() {
        assert_eq!(full_of(r"C:\w\kuai", "docs/a.md"), r"C:\w\kuai\docs\a.md");
        assert_eq!(
            full_of("/home/x/kuai/", "docs/a.md"),
            "/home/x/kuai/docs/a.md"
        );
        assert_eq!(root_name(r"C:\w\kuai"), "kuai");
        assert_eq!(root_name("/"), "/");
        assert_eq!(
            split_absolute(r"C:\a\b.txt"),
            Some(("C:/".into(), "a/b.txt".into()))
        );
    }
}
