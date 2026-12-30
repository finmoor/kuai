//! 文件页：左边是仓库目录的树，右边是打开的文件（编辑器、图片、预览，或者一张「此类文件不在这里显示」的卡片）。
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
//! - 主机上有插件能打开的（[`fr_core::offers::opened_by`]）：压缩包在树里当目录展开，里面的只读；能当文字
//!   打开、又有插件预览的（`.csv`）给「源文件｜预览」两面，见 [`super::preview`]。
//! - PDF 有自己的一页，见 [`super::pdf`]。
//! - 仓库有变化（文件监听）时重列展开着的目录，再看一遍打开的文件：没有没保存的修改就直接
//!   重新载入，有就提示冲突。
//! - 画法在 [`super::files_view`]，新建、改名、删除、上传、下载在 [`super::files_ops`]。

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fr_channel::{Channel, FsEntry, FsStat, FsWrite};
use fr_core::i18n::tr;
use fr_core::offers::{self, OpenedBy};
use fr_core::preview::Refusal;
use fr_core::protocol::{ApiError, FsRotate};
use fr_core::repo::FilesKind;
use fr_core::status::{Kind, Status};
use fr_core::tf;
use futures::FutureExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{EditorState, InputEvent, InputState, Position, Search, TabSize};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::html::WebPreview;
use super::outline::Outline;
use super::{Page, RepoView};
pub(crate) use fr_ui::copies::{copies_dir, local_file_name, modified, same_version};
use fr_ui::images::KeptImage;
use fr_ui::open_with::{is_html, is_markdown};

// 编码和换行、扩展名、名字和过滤的规矩在 fr-core（和网页端共用）
pub(super) use fr_core::textfile::{
    Encoding, IMAGE_LIMIT, TEXT_LIMIT, decode, encode, language, split,
};
use fr_core::textfile::{ImageKind, MATCH_MAX, looks_pdf, match_rank};

/// 按扩展名分：在编辑器里打开、当图片显示，还是不在这里显示。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    Text,
    Image(ImageFormat),
    /// 不在这里显示的文件，带着它是哪一类（「PDF 文档」「视频」……）
    Opaque(&'static str),
}

pub(super) fn classify(path: &str) -> Class {
    match fr_core::textfile::classify(path) {
        fr_core::textfile::Class::Text => Class::Text,
        fr_core::textfile::Class::Opaque(kind) => Class::Opaque(kind),
        fr_core::textfile::Class::Image(kind) => Class::Image(match kind {
            ImageKind::Png => ImageFormat::Png,
            ImageKind::Jpeg => ImageFormat::Jpeg,
            ImageKind::Gif => ImageFormat::Gif,
            ImageKind::Webp => ImageFormat::Webp,
            ImageKind::Svg => ImageFormat::Svg,
            ImageKind::Bmp => ImageFormat::Bmp,
            ImageKind::Ico => ImageFormat::Ico,
        }),
    }
}

/// 这种文件默认自动换行（文档、纯文本）；代码默认不换。
fn wraps(path: &str) -> bool {
    matches!(language(path).0, "markdown" | "text")
}

/// 读回来的内容能直接显示：是文字、图片，也没超过上限。
fn readable(class: Class, stat: &FsStat, bytes: &[u8]) -> bool {
    match class {
        Class::Opaque(_) => false,
        Class::Image(_) => stat.size <= IMAGE_LIMIT,
        Class::Text => stat.size <= TEXT_LIMIT && decode(bytes).is_some(),
    }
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
    pub(crate) image: KeptImage,
    /// 宽、高（读得出来的话），照片照 EXIF 转正以后的
    pub(crate) size: Option<(u32, u32)>,
    /// 顺时针转了几个 90°，还没存。只是显示，关掉不问
    pub(crate) turns: u8,
    /// 转了存不回的原因
    pub(crate) fixed: Option<SharedString>,
    pub(crate) saving: bool,
    pub(crate) focus: FocusHandle,
    save_task: Option<Task<()>>,
}

impl ImageDoc {
    /// 现在看着的宽、高。
    pub(crate) fn seen_size(&self) -> Option<(u32, u32)> {
        let (width, height) = self.size?;
        Some(match self.turns % 2 {
            0 => (width, height),
            _ => (height, width),
        })
    }

    /// 转过了，能存。
    pub(crate) fn can_save(&self) -> bool {
        self.turns != 0 && !self.saving && self.fixed.is_none()
    }
}

/// 图片的宽、高，照片照 EXIF 的方向（GPUI 解图时也照它转正）。读不出来的是 None。
fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    use image::ImageDecoder as _;
    use image::metadata::Orientation::*;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    let mut decoder = reader.with_guessed_format().ok()?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    Some(match decoder.orientation().ok()? {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (height, width),
        _ => (width, height),
    })
}

/// 不在这里显示的文件为什么不显示。
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Opaque {
    /// 这一类文件（PDF、表格、视频……）不显示
    Kind(&'static str),
    /// 内容不是文字
    Binary,
    /// 太大
    Large,
    /// 有插件能转，这个文件转不了：给人看的原因（坏了、太大、加了密）
    Refused(SharedString),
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
    /// 插件转出来能看的（见 [`super::preview`]）：有就画它，不画卡片
    pub(super) shown: Option<Entity<super::preview::Shown>>,
    /// 在这里看的 PDF（见 [`super::pdf`]）：画它的那一页，不画卡片
    pub(super) pdf: bool,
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
    /// 有两面的（[`OpenFile::has_preview`]）看的是预览，不是源文件（见 [`RepoView::toggle_preview`]）
    pub(crate) rendered: bool,
    /// 看哪一面已经定了（切换过、要跳到某一行）；没定的读进来时照这种后缀上次的
    picked: bool,
    /// 主机上谁打开它（见 [`RepoView::follow_openers`]）
    pub(crate) by: OpenedBy,
    /// 能当文字打开的：插件转出来的那一面（见 [`RepoView::turn_side`]）
    pub(super) side: super::preview::Side,
    /// 网页的预览、看 PDF 的那一页，头一次看时才有（见 [`super::html`]、[`super::pdf`]）
    pub(super) web: Option<WebPreview>,
    /// 编辑器里的文字第几版：打了字、重新读过就加一
    pub(super) edition: u64,
    /// Markdown 排好的那一面，头一次看时才有
    pub(super) page: Option<super::markdown::MdPage>,
    pub(super) outline: Outline,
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

    pub(super) fn image(&self) -> Option<&ImageDoc> {
        match &self.body {
            Body::Image(doc) => Some(doc),
            _ => None,
        }
    }

    pub(super) fn image_mut(&mut self) -> Option<&mut ImageDoc> {
        match &mut self.body {
            Body::Image(doc) => Some(doc),
            _ => None,
        }
    }

    pub(super) fn opaque_mut(&mut self) -> Option<&mut OpaqueDoc> {
        match &mut self.body {
            Body::Opaque(doc) => Some(doc),
            _ => None,
        }
    }

    /// 能在预览和源文件之间切的。
    pub(super) fn has_preview(&self) -> bool {
        self.text().is_some()
            && (is_markdown(&self.path) || is_html(&self.path) || self.previewer())
    }

    /// 主机上有插件能预览它。
    fn previewer(&self) -> bool {
        self.by.kind == "preview"
    }

    /// 有两面的，看的是预览。
    pub(super) fn previewing(&self) -> bool {
        self.rendered && self.has_preview()
    }

    /// 能当文字打开的，看的是插件转出来的那一面。
    pub(super) fn via_plugin(&self) -> bool {
        self.previewing() && self.previewer()
    }

    /// 不能当文字打开、插件转出来看的，和 PDF：改不了。
    pub(super) fn converted(&self) -> bool {
        matches!(&self.body, Body::Opaque(doc) if doc.pdf || doc.shown.is_some())
    }

    /// 正看着的插件转出来的那一份。
    pub(super) fn shown(&self) -> Option<&Entity<super::preview::Shown>> {
        match &self.body {
            Body::Opaque(doc) => doc.shown.as_ref(),
            _ if self.via_plugin() => self.side.shown.as_ref(),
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
#[derive(Clone, Default)]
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
    /// 当目录打开的文件（压缩包）
    pub(crate) zip: bool,
    /// 在压缩包里：只读
    pub(crate) inside: bool,
    /// 不是文件：上面那个目录正在读，或读不出来的原因（为真）
    pub(crate) note: Option<(SharedString, bool)>,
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
    /// 列不出来的目录和原因
    broken: HashMap<String, SharedString>,
    /// 头一次列、过了 [`SLOW`] 还没列完的
    slow: HashSet<String>,
    /// 展开过的压缩包，和列它时的样子（大小、修改时间）：没变的不重列
    stamps: HashMap<String, Option<(u64, u64)>>,
    /// 哪台电脑（查它上面的插件），那里哪些后缀的文件当目录打开
    host: String,
    folders: Vec<String>,
    /// 插件变了：显示着的文件由谁打开重新看一遍
    openers_stale: bool,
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
    /// 窄得放不下大纲时，它盖在内容上开着
    pub(super) outline_over: bool,
    /// 内容那一块多宽（画过才知道）
    pub(super) page_width: Rc<Cell<Pixels>>,
}

/// 等着打开的仓库里的路径（见 [`Files::shown`]）：路径、行列、是不是目录。
struct Shown {
    path: String,
    at: Option<(u32, u32)>,
    dir: bool,
}

/// 头一次列一层，这么久还没列完的写「正在读取…」
const SLOW: Duration = Duration::from_millis(300);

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
            broken: HashMap::new(),
            slow: HashSet::new(),
            stamps: HashMap::new(),
            host: String::new(),
            folders: Vec::new(),
            openers_stale: true,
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
            outline_over: false,
            page_width: Rc::default(),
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

    /// 这个名字的文件当目录打开。
    fn foldered(&self, name: &str) -> bool {
        let low = name.to_lowercase();
        let ends = |end: &String| {
            low.strip_suffix(end.as_str())
                .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
        };
        self.folders.iter().any(ends) && offers::opened_by(&self.host, name).kind == "files"
    }

    /// `path` 在哪个压缩包里；不在的是 None，压缩包自己不算。里面的只读。名字像压缩包的目录不算。
    pub(super) fn archive_of<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.match_indices('/')
            .map(|(at, _)| &path[..at])
            .find(|one| self.foldered(split(one).1) && !self.is_dir(one))
    }

    /// 是一个当目录打开的压缩包。
    pub(super) fn is_archive(&self, path: &str) -> bool {
        self.foldered(split(path).1) && !self.is_dir(path) && self.archive_of(path).is_none()
    }

    /// 在它旁边做事（新建会话、上传）时的目录：压缩包里的是压缩包所在的目录。
    pub(super) fn dir_beside<'a>(&self, path: &'a str) -> &'a str {
        split(self.archive_of(path).unwrap_or(path)).0
    }

    fn stamp_of(&self, zip: &str) -> Option<(u64, u64)> {
        let (dir, name) = split(zip);
        let entry = self.dirs.get(dir)?.iter().find(|one| one.name == name)?;
        Some((entry.size, entry.mtime))
    }

    /// 刚列完 `dir`：里面换了内容的压缩包，展开着的那几层要重列。
    fn changed_inside(&self, dir: &str) -> Vec<String> {
        let changed = |zip: &&String| {
            zip.as_str() != dir && split(zip).0 == dir && self.stamp_of(zip) != self.stamps[*zip]
        };
        let zips: Vec<&String> = self.stamps.keys().filter(changed).collect();
        let inside = |one: &&String| {
            (zips.iter()).any(|zip| {
                one.strip_prefix(zip.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        self.expanded.iter().filter(inside).cloned().collect()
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
            self.walk("", 0, (false, false), &mut shown);
            rows = filter_rows(&files, shown, &self.needle);
            for row in &mut rows {
                row.inside = self.archive_of(&row.path).is_some();
                row.zip = !row.inside && self.foldered(&row.name);
            }
        } else {
            self.walk("", 0, (false, false), &mut rows);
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

    /// `inherited`：上面的目录被忽略了；`inside`：在压缩包里。
    fn walk(
        &self,
        dir: &str,
        depth: usize,
        (inherited, inside): (bool, bool),
        rows: &mut Vec<TreeRow>,
    ) {
        for entry in self.dirs.get(dir).into_iter().flatten() {
            let path = join(dir, &entry.name);
            let (repo, ignored) = tree_flags(
                entry.dir && self.repos.contains(&path),
                inherited,
                self.ignored.contains(&path),
            );
            if ignored && !self.show_ignored {
                continue;
            }
            let zip = !entry.dir && !inside && self.foldered(&entry.name);
            let open = (entry.dir || zip) && self.expanded.contains(&path);
            rows.push(TreeRow {
                path: path.clone(),
                name: entry.name.clone().into(),
                depth,
                dir: entry.dir,
                link: entry.link,
                open,
                ignored,
                repo,
                zip,
                inside,
                ..TreeRow::default()
            });
            if !open {
                continue;
            }
            self.walk(&path, depth + 1, (ignored, inside || zip), rows);
            let note = match self.broken.get(&path) {
                Some(why) => Some((why.clone(), true)),
                None if self.slow.contains(&path) => Some((tr("正在读取…").into(), false)),
                None => None,
            };
            rows.extend(note.map(|note| TreeRow {
                path: format!("{path}/"),
                depth: depth + 1,
                note: Some(note),
                ..TreeRow::default()
            }));
        }
    }
}

/// 树里一行是不是子仓库、算不算被忽略：`repo` 是子仓库的目录，`inherited` 是上面的目录被忽略了，
/// `listed` 是它自己在被忽略的清单里。子仓库自己不算被忽略，下面的行也就不跟着变淡。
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
        .filter(|row| !row.dir && row.note.is_none() && files.binary_search(&row.path).is_err())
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
            ignored,
            parent: (!parent.is_empty()).then(|| parent.to_string().into()),
            ..TreeRow::default()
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
        self.follow_openers(window, cx);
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

    /// 主机上的插件变了、换了一个打开这种文件的：树里哪些当目录、显示着的文件由谁打开，照新的来。
    fn follow_openers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.as_ref().filter(|_| self.files.openers_stale) else {
            return;
        };
        let files = &mut self.files;
        files.openers_stale = false;
        files.host = channel.machine();
        let folders = offers::folders(&files.host);
        if folders != files.folders {
            files.folders = folders;
            files.rebuild();
        }
        let (host, active) = (files.host.clone(), files.active);
        let Some(tab) = files.tabs.get_mut(active) else {
            return;
        };
        let now = offers::opened_by(&host, &tab.path);
        if now == tab.by {
            return;
        }
        tab.by = now;
        let (id, card) = (tab.id, matches!(tab.body, Body::Opaque(_)));
        match card {
            true => self.load_file(id, window, cx),
            false => self.turn_side(id, window, cx),
        }
        cx.notify();
    }

    /// 应用的状态变了（主机上的插件可能装了、停了、换了）：显示着的不一样了才重画。
    pub(super) fn openers_changed(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.as_ref().filter(|_| self.page == Page::Files) else {
            self.files.openers_stale = true;
            return;
        };
        let host = channel.machine();
        let tab = self.files.active_tab();
        let same = host == self.files.host
            && offers::folders(&host) == self.files.folders
            && tab.is_none_or(|tab| offers::opened_by(&host, &tab.path) == tab.by);
        if !same {
            self.files.openers_stale = true;
            cx.notify();
        }
    }

    /// 仓库里的 `path` 在这台主机上当目录打开（压缩包）。
    fn opens_as_folder(&self, path: &str) -> bool {
        self.opener_of(path).kind == "files"
    }

    /// 切到文件页时：焦点放到打开的文件上，没有就放到树上。
    pub(super) fn focus_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.files.active_tab();
        if let Some(web) = tab.and_then(OpenFile::shown_web) {
            return web.focus_handle(cx).focus(window, cx);
        }
        match (tab.and_then(OpenFile::shown), tab.and_then(OpenFile::text)) {
            (Some(shown), _) => shown.focus_handle(cx).focus(window, cx),
            (_, Some(doc)) => doc.editor.focus_handle(cx).focus(window, cx),
            _ => match tab.and_then(OpenFile::image) {
                Some(doc) => doc.focus.focus(window, cx),
                None => self.files.focus.focus(window, cx),
            },
        }
    }

    /// 键盘焦点是不是在文件页里（树、过滤框、编辑器或者预览着的网页）。
    pub(super) fn files_focused(&self, window: &Window, cx: &App) -> bool {
        self.files.focus.is_focused(window)
            || self.files.filter.focus_handle(cx).is_focused(window)
            || self.files.tabs.iter().any(|tab| {
                let editor = tab.text().map(|doc| doc.editor.focus_handle(cx));
                let web = tab.shown_web().map(|web| web.focus_handle(cx));
                let image = tab.image().map(|doc| doc.focus.clone());
                (editor.into_iter().chain(web).chain(image)).any(|focus| focus.is_focused(window))
            })
    }

    /// 列一个目录（相对仓库根，空字符串是根）。
    pub(super) fn list_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.fs_list(&self.entry.path, &dir);
        let key = dir.clone();
        let zip = match self.files.is_archive(&dir) {
            true => Some(dir.as_str()),
            false => self.files.archive_of(&dir),
        };
        if let Some(zip) = zip.map(str::to_string) {
            let stamp = self.files.stamp_of(&zip);
            self.files.stamps.insert(zip, stamp);
        }
        let first = !dir.is_empty() && !self.files.dirs.contains_key(&dir);
        let late = first.then(|| {
            let dir = dir.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SLOW).await;
                this.update(cx, |this, cx| {
                    this.files.slow.insert(dir);
                    this.files.rebuild();
                    cx.notify();
                })
                .ok();
            })
        });
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            drop(late);
            this.update(cx, |this, cx| {
                this.files.listing.remove(&dir);
                this.files.slow.remove(&dir);
                this.files.broken.remove(&dir);
                let mut again = Vec::new();
                match result {
                    Ok(mut entries) => {
                        sort_entries(&mut entries);
                        if dir.is_empty() {
                            this.files.loaded = true;
                            this.files.error = None;
                        }
                        this.files.dirs.insert(dir.clone(), entries);
                        again = this.files.changed_inside(&dir);
                    }
                    Err(err) if dir.is_empty() => {
                        this.files.error =
                            Some(tf!("读取目录失败：{err}", err = format!("{:#}", err)).into());
                    }
                    // 目录没了（被删、被改名）：收起来
                    Err(_) if this.files.dirs.remove(&dir).is_some() => {
                        this.files.expanded.remove(&dir);
                    }
                    Err(err) => {
                        let why = ApiError::from_anyhow(&err).message;
                        this.files.broken.insert(dir, why.into());
                    }
                }
                for dir in again {
                    this.list_dir(dir, cx);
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
                    log::warn!("Could not list repository files: {err:#}");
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
                    Err(err) => log::warn!("Could not list files in submodule {sub}: {err:#}"),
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
            // 压缩包里的等它自己变了再列（见 `list_dir`）
            let files = &self.files;
            let dirs: Vec<String> = (files.dirs.keys())
                .chain(files.broken.keys().filter(|dir| expanded.contains(*dir)))
                .filter(|dir| !files.is_archive(dir) && files.archive_of(dir).is_none())
                .cloned()
                .collect();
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
        match &self.status {
            Some(status) => self.files.set_status(status),
            // 不是仓库了（见 `become_plain`）：标记、变淡的都不算了
            None if self.plain => self.files.set_status(&Default::default()),
            None => {}
        }
        if self.page == Page::Files || self.files.loaded {
            self.refresh_files(cx);
        }
    }

    /// 看一遍打开的文件在磁盘上变了没有。
    fn check_open_files(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.files.tabs.iter().map(|tab| tab.id).collect();
        for id in ids {
            self.check_open_file(id, cx);
        }
    }

    /// 看这个打开着的文件在磁盘上变了没有。
    pub(super) fn check_open_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let (Some(channel), repo) = (self.channel.clone(), self.entry.path.clone()) else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let saving =
            tab.text().is_some_and(|doc| doc.saving) || tab.image().is_some_and(|doc| doc.saving);
        if saving || matches!(tab.body, Body::Loading) {
            return;
        }
        let epoch = tab.epoch;
        let request = channel.fs_stat(&repo, &tab.path);
        tab.stat_task = Some(cx.spawn(async move |this, cx| {
            let Ok(stat) = request.await else {
                return;
            };
            this.update(cx, |this, cx| this.file_stat_checked(id, epoch, stat, cx))
                .ok();
        }));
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
        if row.note.is_some() {
            return;
        }
        self.files.selected = Some(row.path.clone());
        self.files.focus.focus(window, cx);
        if row.zip && self.files.filtering() {
            // 过滤出来的压缩包：回到树里展开
            self.go_to_dir(row.path.clone(), window, cx);
        } else if row.dir || row.zip {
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

    /// 一个目录（或压缩包）在目录树里显示出来、展开，焦点给目录树。在过滤着的先清掉过滤。
    pub(super) fn go_to_dir(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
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
        // 停不到「正在读取…」这种行上：往下走的停到它下面，下面没有了的停在它上面
        let stop = |at: usize| {
            let down = !matches!(key, "up" | "pageup" | "end");
            let file = |at: &usize| rows[*at].note.is_none();
            let (below, above) = ((at..rows.len()).find(file), (0..=at).rev().find(file));
            match down {
                true => below.or(above),
                false => above.or(below),
            }
            .unwrap_or(0)
        };
        let move_to = |this: &mut Self, at: usize, cx: &mut Context<Self>| {
            let at = stop(at);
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
            ("right", Some(at)) if (rows[at].dir || rows[at].zip) && !rows[at].open => {
                self.click_tree_row(&rows[at].clone(), 1, window, cx);
            }
            ("left", Some(at)) if rows[at].open => {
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
            ("f2", Some(at)) if !rows[at].inside => {
                self.rename_dialog(rows[at].path.clone(), window, cx)
            }
            ("delete", Some(at)) if !rows[at].inside => {
                self.delete_dialog(rows[at].path.clone(), window, cx)
            }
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
            picked: false,
            by: OpenedBy::default(),
            side: Default::default(),
            web: None,
            edition: 0,
            page: None,
            outline: Outline::default(),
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

    /// 看预览（树里右键「打开预览」）：切到文件页，打开它，显示成转好、排好的样子。
    pub(super) fn preview_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_page(Page::Files, window, cx);
        self.open_file(path.clone(), false, window, cx);
        if let Some(tab) = self.files.tabs.iter_mut().find(|tab| tab.path == path) {
            (tab.rendered, tab.picked) = (true, true);
            let id = tab.id;
            self.turn_side(id, window, cx);
        }
        self.reveal_in_tree(&path, cx);
        self.files.md_images.clear();
        self.start_md_images(cx);
        cx.notify();
    }

    /// 现在能不能在预览和源文件之间切：在文件页上，当前打开的有两面（[`OpenFile::has_preview`]，命令面板
    /// 按它灰）。
    pub fn can_toggle_preview(&self) -> bool {
        self.page == Page::Files
            && (self.files.tabs.get(self.files.active)).is_some_and(OpenFile::has_preview)
    }

    /// 当前的文件在预览和源文件之间切换（工具栏的「预览」、Ctrl+Shift+V）。只有一面的、不在文件页上时
    /// 不做什么。插件预览的按后缀记着看的哪一面，下次先看它。
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_toggle_preview() {
            return;
        }
        let Some(tab) = self.files.tabs.get_mut(self.files.active) else {
            return;
        };
        tab.rendered = !tab.rendered;
        tab.picked = true;
        log::info!(
            "Switched to {}",
            if tab.rendered { "preview" } else { "source" }
        );
        let id = tab.id;
        if tab.previewer() {
            let (extension, rendered) = (tab.by.extension.clone(), tab.rendered);
            self.app.update(cx, |app, cx| {
                app.update_settings(cx, |settings| {
                    settings.preview_sides.insert(extension, rendered);
                })
            });
            if rendered {
                self.turn_side(id, window, cx);
                self.focus_files(window, cx);
                cx.notify();
                return;
            }
        }
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        match (tab.rendered, tab.text()) {
            // 回到源文件：焦点放回编辑器，接着就能打字
            (false, Some(doc)) => doc.editor.focus_handle(cx).focus(window, cx),
            (true, _) if is_html(&tab.path) => {
                if let Some(web) = self.html_preview(id, window, cx) {
                    web.focus_handle(cx).focus(window, cx);
                }
            }
            // 打开预览时图片重新读（主机上可能换过）
            _ => {
                self.files.md_images.clear();
                self.start_md_images(cx);
            }
        }
        cx.notify();
    }

    /// 从 Git 页过来：切到文件页，打开这个文件并在树里显示出来。
    /// 压缩包在树里展开。
    pub(super) fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.opens_as_folder(&path) {
            return self.show_path(path, None, true, window, cx);
        }
        self.show_page(Page::Files, window, cx);
        self.open_file(path.clone(), false, window, cx);
        self.reveal_in_tree(&path, cx);
    }

    /// 终端里按住 Ctrl 单击了仓库里的 `path`（相对仓库根，`/` 分隔）：切到文件页打开它，带行号的
    /// （`at`，从 1 起）光标跳到那一行；目录在树里展开、选中（左栏收着的展开：目录只在树里看得到）；仓库根
    /// （空的）只切到文件页。
    pub fn show_path(
        &mut self,
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!("Opening repository file {path} from terminal (line and column: {at:?})");
        // 仓库刚打开、还没连上：读不了文件、列不了目录，连上后再来（见 `sync_files`）
        if self.channel.is_none() {
            self.files.shown = Some(Shown { path, at, dir });
            self.show_page(Page::Files, window, cx);
            return;
        }
        if dir || path.is_empty() || self.opens_as_folder(&path) {
            self.show_page(Page::Files, window, cx);
            self.follow_openers(window, cx);
            if self.sidebar_hidden(cx) {
                self.toggle_sidebar(window, cx);
            }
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
        // 要跳到行的看源文件
        (tab.rendered, tab.picked) = (false, true);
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
        let pdf = super::pdf::embeds(&path, cx);
        let request = match class {
            // 名字是 PDF 的再看开头是不是
            Class::Opaque(_) if pdf => channel.fs_read(&repo, &path, 0, super::pdf::HEAD, None),
            // 不显示的那几类不用读内容，看一眼大小就行
            Class::Opaque(_) => {
                let stat = channel.fs_stat(&repo, &path);
                async move { Ok((stat.await?, Vec::new())) }.boxed()
            }
            Class::Image(_) => channel.fs_open(&repo, &path, IMAGE_LIMIT),
            Class::Text => channel.fs_open(&repo, &path, TEXT_LIMIT),
        };
        let by = offers::opened_by(&channel.machine(), &path);
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        tab.by = by;
        tab.epoch += 1;
        let accept = super::preview::accepts(cx);
        tab.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let pdf = matches!(&result, Ok((_, bytes)) if pdf && looks_pdf(bytes));
            // 不能直接显示的：主机上有插件能转就去转
            let asked = match &result {
                _ if pdf => None,
                Ok((stat, bytes)) if stat.exists && !stat.dir && !readable(class, stat, bytes) => {
                    super::preview::ask(&channel, &repo, &path, accept).await
                }
                _ => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.file_loaded(id, (class, pdf), result, asked, window, cx)
            })
            .ok();
        }));
    }

    fn file_loaded(
        &mut self,
        id: u64,
        (class, pdf): (Class, bool),
        result: anyhow::Result<(FsStat, Vec<u8>)>,
        asked: Option<super::preview::Asked>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = self.files.tabs.iter().find(|tab| tab.id == id);
        let inside = opened.is_some_and(|tab| self.files.archive_of(&tab.path).is_some());
        let rotates = self.channel.as_ref().is_some_and(Channel::rotates);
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
        let changed = tab.deleted || !same_version(&tab.stat, &stat);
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
                    shown: None,
                    pdf: false,
                    task: None,
                    poll: None,
                })
            }
        };
        // 问过插件的：转好了画出来，转不了写明原因，没问到的可以重试
        match asked {
            Some(Err(Refusal::Failed(err))) => {
                tab.body = Body::Failed(tf!("读取文件失败：{err}", err).into());
                return;
            }
            Some(Err(Refusal::Why(why))) => {
                opaque(tab, Opaque::Refused(why.into()));
                if let Some(doc) = tab.opaque_mut() {
                    doc.shown = None;
                }
                return;
            }
            Some(Ok(preview)) => {
                opaque(tab, Opaque::Binary);
                let old = tab.opaque_mut().and_then(|doc| doc.shown.take());
                let first = old.is_none();
                let shown = self.preview_shown(id, preview, old, window, cx);
                if let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::opaque_mut) {
                    doc.shown = Some(shown);
                }
                if first && self.may_focus(id, window, cx) {
                    self.focus_files(window, cx);
                }
                return;
            }
            // 没有插件能转（或刚停用）：照原来的
            Some(Err(Refusal::None)) | None => {
                if let Some(doc) = tab.opaque_mut() {
                    doc.shown = None;
                }
            }
        }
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
                let was = tab.is_pdf();
                if let Some(doc) = tab.opaque_mut() {
                    doc.pdf = pdf;
                }
                match (was, pdf) {
                    (true, true) if changed => self.renew_pdf(id, window, cx),
                    (false, true) => {
                        self.pdf_view(id, window, cx);
                        if self.may_focus(id, window, cx) {
                            self.focus_files(window, cx);
                        }
                    }
                    (true, false) => tab.web = None,
                    _ => {}
                }
                return;
            }
            _ if stat.size > limit => {
                opaque(tab, Opaque::Large);
                return;
            }
            Class::Image(format) => {
                let fixed = match rotates {
                    _ if inside || stat.readonly => Some(tr("只读").into()),
                    false => Some(tr("此主机的常驻进程版本过旧，请更新").into()),
                    true => fr_core::rotate::savable(&bytes).err().map(Into::into),
                };
                let size = image_size(&bytes);
                let image = KeptImage::new(Image::from_bytes(format, bytes), cx);
                // 重新读了一遍、内容没变的：转到哪还是哪
                let old = tab.image();
                let turns = old.filter(|old| old.image == image);
                let turns = turns.map_or(0, |old| old.turns);
                let focus = old.map(|old| old.focus.clone());
                tab.body = Body::Image(ImageDoc {
                    image,
                    size,
                    turns,
                    fixed,
                    saving: false,
                    focus: focus.unwrap_or_else(|| cx.focus_handle()),
                    save_task: None,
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
        tab.edition += 1;
        let path = tab.path.clone();
        let readonly = (decoded.readonly).or(inside.then(|| tr("压缩包中的文件只读。")));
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
            doc.readonly = readonly;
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
            self.reload_html(id, cx);
            self.turn_side(id, window, cx);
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
        if self.may_focus(id, window, cx) {
            editor.focus_handle(cx).focus(window, cx);
        }
        let sides = &self.app.read(cx).settings.preview_sides;
        let last = |by: &OpenedBy| sides.get(&by.extension).copied();
        let Some(tab) = self.files.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        if !tab.picked && tab.by.kind == "preview" {
            tab.rendered = last(&tab.by).unwrap_or(tab.by.first);
        }
        tab.picked = true;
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
            readonly,
            wrap,
            language: label,
            saving: false,
            conflict: false,
            save_task: None,
            _subscription: subscription,
        });
        self.turn_side(id, window, cx);
    }

    /// 刚读回来的这个文件正显示着，人也没在过滤框、目录树里：焦点可以放进去。
    pub(super) fn may_focus(&self, id: u64, window: &Window, cx: &App) -> bool {
        self.page == Page::Files
            && self.files.active_tab().is_some_and(|tab| tab.id == id)
            && !self.files.filter.focus_handle(cx).is_focused(window)
            && !self.files.focus.is_focused(window)
    }

    /// 编辑器里的内容变了：算一下和磁盘上的还一不一样；预览的标签改过就留下。
    fn file_edited(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        tab.edition += 1;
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
    /// 把焦点放到按名称过滤文件的框里。正预览着的网页、PDF 有自己的查找条，Markdown 先回到源文件（查找条在
    /// 编辑器上）。
    pub(super) fn find_in_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_in_preview(window, cx) {
            return;
        }
        let tab = self.files.active_tab();
        let web = tab.and_then(OpenFile::shown_web);
        if let Some(web) = web.filter(|_| tab.is_some_and(OpenFile::is_pdf)) {
            if web.read(cx).press_ctrl("f") {
                web.focus_handle(cx).focus(window, cx);
            }
            return;
        }
        if web.is_some_and(|web| web.read(cx).find()) {
            return;
        }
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

    /// 标签关掉以后的收尾：下载到本机的那份副本删掉；没有别的预览了，预览里的图片不留着。
    fn forget_tab(&mut self, tab: OpenFile) {
        if !self.files.tabs.iter().any(OpenFile::previewing) {
            self.files.md_images.clear();
        }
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
        let Some(tab) = self.files.active_tab() else {
            return;
        };
        match (tab.id, tab.image().is_some()) {
            (id, true) => self.save_turned(id, window, cx),
            (id, false) => self.save_file(id, false, window, cx),
        }
    }

    /// 图片转了 `turns` 个 90°（只是显示）。
    pub(super) fn turn_image(&mut self, id: u64, turns: u8, cx: &mut Context<Self>) {
        if let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::image_mut)
            && !doc.saving
        {
            doc.turns = turns;
            cx.notify();
        }
    }

    /// 把转过方向的图片存回文件。磁盘上的已经被别的程序改了就不存，照磁盘上的重新读。
    pub(super) fn save_turned(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(channel), repo) = (self.channel.clone(), self.entry.path.clone()) else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let (path, stat) = (tab.path.clone(), tab.stat);
        let Some(doc) = tab.image_mut().filter(|doc| doc.can_save()) else {
            return;
        };
        let request = channel.fs_rotate(FsRotate {
            repo,
            path,
            turns: doc.turns,
            expect: stat.into(),
            confine: false,
        });
        doc.saving = true;
        doc.save_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.files.tab_mut(id) else {
                    return;
                };
                // 存的这段时间里查到的都不算数
                tab.epoch += 1;
                cx.notify();
                let written = match result {
                    Ok(written) => written,
                    Err(err) => {
                        if let Some(doc) = tab.image_mut() {
                            doc.saving = false;
                        }
                        let text = tf!("保存失败：{err}", err = format!("{:#}", err));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                        return;
                    }
                };
                if written.conflict {
                    let text = tr("其他程序已修改此文件，旋转未保存。");
                    window.push_notification(Notification::warning(text), cx);
                } else {
                    tab.preview = false;
                }
                // 照磁盘上的重新读：读回来以前还画着转过的，不闪回旧方向
                this.load_file(id, window, cx);
                this.refresh(cx);
            })
            .ok();
        }));
        cx.notify();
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
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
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
                    this.reload_html(id, cx);
                    this.turn_side(id, window, cx);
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
                        // 原来的地址没了，画的时候照新的路径再开
                        tab.web = None;
                        tab.by = offers::opened_by(&self.files.host, &tab.path);
                        tab.rendered &= tab.has_preview();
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
        Class, Encoding, TreeRow, classify, decode, encode, filter_rows, indent_of, language,
        local_file_name, tree_flags,
    };
    use fr_core::i18n::tr;
    use fr_core::textfile::extension;
    use gpui_kit::ImageFormat;

    #[test]
    fn 过滤时子仓库里的_树里列着的被忽略的文件都搜得到_不重复() {
        let tree_row = |path: &str, dir: bool, ignored: bool| TreeRow {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().to_string().into(),
            dir,
            ignored,
            ..TreeRow::default()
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
