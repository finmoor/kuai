//! 插件的页面、面板画成什么（协议见 [`fr_core::view`]）。收到的一块块并进现在的（[`Open::take`]），改动拆成
//! 行、表单列成格，要写的字都写好（[`Drawn`]），各端照着画。标题栏上有哪些页面、放不下时收哪些也在这里。

use std::collections::BTreeMap;

use fr_core::agent::{self, EditOp, Hunk};
use fr_core::form::{self, Values};
use fr_core::i18n::{tr, trc};
use fr_core::offers::{self, What};
use fr_core::patchfile::unquote;
use fr_core::plugins::{self, Plugins};
use fr_core::tf;
use fr_core::view::{Align, Block, Button, Chunk, ICONS, Item, Shape, Shown, State, Status, Style};

use crate::chat::{FileView, file_diff};
use crate::form::FormCell;

/// 一个文件的改动最多画这么多行，再多的写「还有几行」
const LINES: usize = 1000;

/// 标题栏上的一个页面，会话详情里的一个面板，表单里能选的一个密钥来源。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewTab {
    /// `插件/编号`：打开它用
    pub key: String,
    pub plugin: String,
    /// 界面上写是哪个插件的；随 Kuai 提供的是空的，不写
    pub by: String,
    pub id: String,
    pub name: String,
    /// SVG 的文字，单色，当遮罩上色；没有的是空的，画插件通用的图标
    pub icon: String,
    /// 页面：放在标题栏上（手机上是首页的「插件」）；不放的从快速打开、插件的命令打开
    pub bar: bool,
}

/// 主机 `machine` 上的插件给的 `kind`（`page`、`panel`、`secret`）：先照插件的名字、再照清单里的先后。
pub fn tabs(machine: &str, kind: &str) -> Vec<ViewTab> {
    let mut all: Vec<ViewTab> = (offers::of(machine, kind).into_iter())
        .map(|one| ViewTab {
            key: one.key(),
            bar: matches!(one.what, What::Page { bar: true }),
            name: one.shown().to_string(),
            by: one.by().to_string(),
            plugin: one.plugin,
            id: one.id,
            icon: one.icon,
        })
        .collect();
    all.sort_by(|a, b| a.plugin.cmp(&b.plugin));
    all
}

/// 页面打不开是为什么、能怎么办（[`blocked`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewBlocked {
    /// 画哪个图标：`off` 停用、没装，`changed` 要重新确认，`broken` 用不了
    pub look: String,
    pub title: String,
    pub text: String,
    /// 「启用」「重新确认」：点了先弹启用前的确认框；空的没有这个按钮
    pub action: String,
}

/// 停在插件 `name` 的一个页面上，[`tabs`] 里已经没有它：停用了、文件变了、卸掉了、换成没有这个页面的一版。
pub fn blocked(plugins: &Plugins, name: &str) -> ViewBlocked {
    let made = |look: &str, title: String, text: &str, action: &str| ViewBlocked {
        look: look.to_string(),
        title,
        text: text.to_string(),
        action: action.to_string(),
    };
    let Some(one) = plugins.plugins.iter().find(|one| one.name == name) else {
        return made("off", tf!("插件「{name}」未安装", name), "", "");
    };
    match one.state {
        plugins::State::Enabled => made("off", tr("未找到此页面").to_string(), "", ""),
        plugins::State::Disabled => made("off", tf!("插件「{name}」已停用", name), "", tr("启用")),
        plugins::State::Unconfirmed => {
            made("off", tf!("插件「{name}」未启用", name), "", tr("启用"))
        }
        plugins::State::Changed => made(
            "changed",
            tr("插件文件已更改").to_string(),
            tr("重新确认后才会运行。"),
            tr("重新确认"),
        ),
        plugins::State::Broken => {
            made("broken", tf!("插件「{name}」无法使用", name), &one.note, "")
        }
    }
}

/// 标题栏的一个标签画成什么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum Fit {
    /// 图标和名字
    Full,
    /// 只有图标
    Icon,
    /// 收进「更多页面」
    Hidden,
}

/// 一排标签放进 `room` 那么宽。`widths` 是各个带名字、只留图标时多宽，`more` 是「更多页面」按钮多宽，`on`
/// 是选中的。先把没选中的只留图标，还放不下的从后往前收；都收了还不行，选中的也只留图标、再收进去。
pub fn fit(widths: &[(f32, f32)], on: Option<usize>, room: f32, more: f32) -> Vec<Fit> {
    let picked = |at: usize| on == Some(at);
    let width = |fits: &[Fit]| -> f32 {
        let shown: f32 = (fits.iter().zip(widths))
            .map(|(fit, (full, icon))| match fit {
                Fit::Full => *full,
                Fit::Icon => *icon,
                Fit::Hidden => 0.0,
            })
            .sum();
        shown
            + if fits.contains(&Fit::Hidden) {
                more
            } else {
                0.0
            }
    };
    let mut fits = vec![Fit::Full; widths.len()];
    if width(&fits) <= room {
        return fits;
    }
    for (at, fit) in fits.iter_mut().enumerate() {
        if !picked(at) {
            *fit = Fit::Icon;
        }
    }
    for at in (0..widths.len()).rev() {
        if width(&fits) <= room {
            break;
        }
        if !picked(at) {
            fits[at] = Fit::Hidden;
        }
    }
    for less in [Fit::Icon, Fit::Hidden] {
        if let Some(on) = on.filter(|on| *on < widths.len() && width(&fits) > room) {
            fits[on] = less;
        }
    }
    fits
}

/// 画什么。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Drawn {
    /// 开着的这一个：选、点、要网页的票都带着它
    pub view: String,
    /// 插件退出了，正在第几次重新启动：内容变淡、点不了。0 是好好的
    pub attempt: u32,
    /// 「第 2 次尝试」
    pub trying: String,
    pub title: String,
    /// 左栏选着哪一项
    pub item: String,
    /// 左栏；空的不画
    pub side: Vec<ViewItem>,
    /// 标题右边的按钮
    pub buttons: Vec<ViewButton>,
    pub blocks: Vec<ViewBlock>,
    /// 内容是一个网页
    pub web: Option<ViewWeb>,
    /// 内容是一个终端：它的编号
    pub terminal: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewWeb {
    /// 主机上的端口；0 是还没开（插件正在重新启动）
    pub port: u16,
    pub path: String,
    /// 面板里占多高；0 是没说
    pub height: u32,
}

/// 左栏的一项，列表里的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewItem {
    /// 开合照它记：编号，没写的是它在哪
    pub key: String,
    pub id: String,
    pub text: String,
    /// 右边的小字
    pub detail: String,
    /// 前面的点：`ok`、`busy`、`warn`、`error`；没有的是空的
    pub status: String,
    /// 点的提示：「正常」
    pub state: String,
    /// 图标的名字（[`fr_core::view::ICONS`]）；没有的是空的
    pub icon: String,
    /// 写在它上面的小标题；和上一项同一段的是空的
    pub head: String,
    pub children: Vec<ViewItem>,
    /// 点了去哪；不能点的没有
    pub goes: Option<ViewGoes>,
    /// 停上去写什么
    pub tip: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum ViewGoes {
    Url {
        url: String,
    },
    /// 主机上的完整路径
    File {
        path: String,
    },
    Session {
        session: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewButton {
    pub id: String,
    pub text: String,
    /// `primary`、`danger`；普通的是空的
    pub style: String,
    /// 点了先问
    pub confirm: Option<ViewConfirm>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewConfirm {
    pub title: String,
    pub text: String,
    /// 确定的那个按钮上的字
    pub button: String,
}

/// 一块。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewBlock {
    /// 内容换了以后认是不是同一块（表单留着没提交的字，组留着开合）：编号，没写的是它在哪
    pub key: String,
    #[serde(flatten)]
    pub what: ViewShape,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewShape {
    /// Markdown
    Text {
        text: String,
    },
    /// 这一版不认得的种类：原样写它的字
    Plain {
        text: String,
    },
    Code {
        text: String,
        lang: String,
    },
    Diff {
        files: Vec<FileView>,
    },
    /// `path` 是主机上的完整路径
    Image {
        path: String,
        alt: String,
    },
    Table {
        columns: Vec<ViewColumn>,
        rows: Vec<ViewRow>,
        /// 有哪一行带着按钮：多一列
        ops: bool,
        /// 一行都没有时写的字，有行的是空的
        none: String,
    },
    Pairs {
        pairs: Vec<ViewPair>,
    },
    /// 列表。不叫 `List`：Kotlin 那边会盖住自带的 `List`
    Items {
        items: Vec<ViewItem>,
        /// 同表格的
        none: String,
    },
    Form {
        /// 提交时的动作
        id: String,
        cells: Vec<FormCell>,
        submit: String,
        /// 只有一格：按钮接在它右边
        single: bool,
    },
    Buttons {
        buttons: Vec<ViewButton>,
    },
    Progress {
        progress: ViewProgress,
    },
    Group {
        title: String,
        /// 一开始展开着
        open: bool,
        blocks: Vec<ViewBlock>,
    },
}

/// 做到哪了：页面里的一条，命令、按钮执行途中插件报的（[`progress`]）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewProgress {
    pub text: String,
    /// 「3 / 8」；不知道一共多少的是空的
    pub count: String,
    /// 百分之几；不知道的一直在转
    pub percent: Option<f32>,
}

impl ViewProgress {
    fn new(text: &str, done: f64, total: f64) -> ViewProgress {
        ViewProgress {
            text: text.to_string(),
            count: match total > 0.0 {
                true => format!("{} / {}", number(done), number(total)),
                false => String::new(),
            },
            percent: (total > 0.0).then(|| (done / total * 100.0).clamp(0.0, 100.0) as f32),
        }
    }
}

pub fn progress(one: &plugins::Progress) -> ViewProgress {
    ViewProgress::new(&one.text, one.done as f64, one.total as f64)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewColumn {
    pub name: String,
    /// `center`、`right`；靠左的是空的
    pub align: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewRow {
    pub id: String,
    /// 和列一一对应，少了的补空的
    pub cells: Vec<String>,
    pub buttons: Vec<ViewButton>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewPair {
    pub name: String,
    pub value: String,
}

/// 开着的一个页面、面板。
#[derive(Debug, Default)]
pub struct Open(Shown);

impl Open {
    /// 收到一块：现在该画什么。
    pub fn take(&mut self, chunk: Chunk) -> Drawn {
        self.0.take(chunk);
        self.drawn()
    }

    pub fn drawn(&self) -> Drawn {
        let Shown {
            view,
            state,
            attempt,
            content,
        } = &self.0;
        let attempt = match state {
            State::Up => 0,
            State::Restarting => (*attempt).max(1),
        };
        Drawn {
            view: view.clone(),
            attempt,
            trying: match attempt {
                0 => String::new(),
                n => tf!("第 {n} 次尝试", n = n),
            },
            title: content.title.clone(),
            item: content.item.clone(),
            side: items(&content.side, "", false),
            buttons: buttons(&content.buttons),
            blocks: blocks(&content.blocks, ""),
            web: content.web.as_ref().map(|web| ViewWeb {
                port: web.port,
                path: web.path.clone(),
                height: web.height,
            }),
            terminal: (content.terminal.as_ref()).map_or(String::new(), |one| one.term.clone()),
        }
    }

    /// 提交表单 `id`：`typed` 是各格里写着的。没填对的说哪里不对。
    pub fn submit(&self, id: &str, typed: &BTreeMap<String, String>) -> Result<Values, String> {
        match self.0.content.form(id).map(|block| &block.what) {
            Some(Shape::Form { fields, set, .. }) => form::submit(fields, typed, set),
            _ => Err(tr("内容已更新，请重试。").to_string()),
        }
    }
}

fn buttons(all: &[Button]) -> Vec<ViewButton> {
    (all.iter())
        .map(|one| ViewButton {
            id: one.id.clone(),
            text: one.text.clone(),
            style: match one.style {
                Some(Style::Primary) => "primary",
                Some(Style::Danger) => "danger",
                None => "",
            }
            .to_string(),
            confirm: one.confirm.as_ref().map(|sure| ViewConfirm {
                title: sure.title.clone(),
                text: sure.text.clone(),
                button: match sure.button.is_empty() {
                    true => one.text.clone(),
                    false => sure.button.clone(),
                },
            }),
        })
        .collect()
}

/// `at`：它们在哪一层，认没写编号的用。`listed`：列表里的，能点了去别处。
fn items(all: &[Item], at: &str, listed: bool) -> Vec<ViewItem> {
    let mut group = "";
    (all.iter().enumerate())
        .map(|(index, one)| {
            let key = key(&one.id, at, index);
            let head = match one.group != group {
                true => one.group.clone(),
                false => String::new(),
            };
            group = &one.group;
            let (status, state) = match one.status {
                Some(Status::Ok) => ("ok", tr("正常")),
                Some(Status::Busy) => ("busy", tr("进行中")),
                Some(Status::Warn) => ("warn", tr("警告")),
                Some(Status::Error) => ("error", tr("错误")),
                None => ("", ""),
            };
            let goes = listed.then(|| goes(one)).flatten();
            let tip = match &goes {
                Some(ViewGoes::Url { url }) => url.clone(),
                Some(ViewGoes::File { path }) => tf!("在文件页中打开 {path}", path = path),
                Some(ViewGoes::Session { .. }) => tr("打开会话").to_string(),
                None if one.detail.is_empty() => one.text.clone(),
                None => format!("{} · {}", one.text, one.detail),
            };
            ViewItem {
                children: items(&one.children, &key, listed),
                key,
                id: one.id.clone(),
                text: one.text.clone(),
                detail: one.detail.clone(),
                status: status.to_string(),
                state: state.to_string(),
                icon: match ICONS.contains(&one.icon.as_str()) {
                    true => one.icon.clone(),
                    false => String::new(),
                },
                head,
                goes,
                tip,
            }
        })
        .collect()
}

fn key(id: &str, at: &str, index: usize) -> String {
    match id.is_empty() {
        true => format!("{at}.{index}"),
        false => id.to_string(),
    }
}

fn goes(item: &Item) -> Option<ViewGoes> {
    if !item.url.is_empty() {
        Some(ViewGoes::Url {
            url: item.url.clone(),
        })
    } else if !item.path.is_empty() {
        Some(ViewGoes::File {
            path: item.path.clone(),
        })
    } else if !item.session.is_empty() {
        Some(ViewGoes::Session {
            session: item.session.clone(),
        })
    } else {
        None
    }
}

fn blocks(all: &[Block], at: &str) -> Vec<ViewBlock> {
    (all.iter().enumerate())
        .filter_map(|(index, one)| {
            let key = key(&one.id, at, index);
            Some(ViewBlock {
                what: shape(one, &key)?,
                key,
            })
        })
        .collect()
}

fn shape(block: &Block, at: &str) -> Option<ViewShape> {
    Some(match &block.what {
        Shape::Text { text } => ViewShape::Text { text: text.clone() },
        Shape::Code { text, lang } => ViewShape::Code {
            text: text.clone(),
            lang: lang.clone(),
        },
        Shape::Diff { text } => ViewShape::Diff { files: files(text) },
        Shape::Image { path, alt } => ViewShape::Image {
            path: path.clone(),
            alt: alt.clone(),
        },
        Shape::Table { columns, rows } => table(columns, rows),
        Shape::Pairs { pairs } => ViewShape::Pairs {
            pairs: (pairs.iter())
                .map(|(name, value)| ViewPair {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
        },
        Shape::List { items: all } => ViewShape::Items {
            items: items(all, at, true),
            none: none(all.is_empty()),
        },
        Shape::Form {
            fields,
            values,
            set,
            submit,
        } => ViewShape::Form {
            id: block.id.clone(),
            cells: (form::cells(fields, values, set).into_iter())
                .map(FormCell::from)
                .collect(),
            submit: match submit.is_empty() {
                true => trc("表单", "提交").to_string(),
                false => submit.clone(),
            },
            single: matches!(&fields[..], [one] if one.kind != form::Kind::Bool && !one.multiline),
        },
        Shape::Buttons { buttons: all } => ViewShape::Buttons {
            buttons: buttons(all),
        },
        Shape::Progress { text, done, total } => ViewShape::Progress {
            progress: ViewProgress::new(text, *done, *total),
        },
        Shape::Group {
            title,
            blocks: all,
            open,
        } => ViewShape::Group {
            title: title.clone(),
            open: *open,
            blocks: blocks(all, at),
        },
        Shape::Other { text, .. } => ViewShape::Plain {
            text: (!text.is_empty()).then(|| text.clone())?,
        },
    })
}

/// 表格、列表里什么都没有时写的。
fn none(empty: bool) -> String {
    match empty {
        true => tr("暂无内容").to_string(),
        false => String::new(),
    }
}

fn table(columns: &[fr_core::view::Column], rows: &[fr_core::view::Row]) -> ViewShape {
    ViewShape::Table {
        columns: (columns.iter())
            .map(|one| ViewColumn {
                name: one.name.clone(),
                align: match one.align {
                    Some(Align::Center) => "center",
                    Some(Align::Right) => "right",
                    Some(Align::Left) | None => "",
                }
                .to_string(),
            })
            .collect(),
        ops: rows.iter().any(|row| !row.buttons.is_empty()),
        none: none(rows.is_empty()),
        rows: (rows.iter())
            .map(|row| {
                let mut cells = row.cells.clone();
                cells.resize(cells.len().max(columns.len()), String::new());
                ViewRow {
                    id: row.id.clone(),
                    cells,
                    buttons: buttons(&row.buttons),
                }
            })
            .collect(),
    }
}

/// 数写成字：整的不带小数点，别的留一位。
fn number(value: f64) -> String {
    match value.fract() == 0.0 {
        true => format!("{value:.0}"),
        false => format!("{value:.1}"),
    }
}

/// 一个文件的改动。
#[derive(Default)]
struct Patch {
    path: String,
    op: EditOp,
    hunks: Vec<Hunk>,
}

/// 统一格式的对比拆成一个个文件：`git diff` 写的、只有 `---` 和 `+++` 的都认，没有文件头的当一个不知道
/// 名字的文件。
fn files(text: &str) -> Vec<FileView> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all: Vec<Patch> = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        if let Some(names) = line.strip_prefix("diff --git ") {
            all.push(Patch {
                path: new_name(names),
                ..Patch::default()
            });
        } else if let Some((old, new)) = heads(&lines, at) {
            if all.last().is_none_or(|last| !last.hunks.is_empty()) {
                all.push(Patch::default());
            }
            if let Some(last) = all.last_mut() {
                match (old, new) {
                    (old, "/dev/null") => (last.path, last.op) = (bare(old), EditOp::Delete),
                    ("/dev/null", new) => (last.path, last.op) = (bare(new), EditOp::Add),
                    (_, new) => last.path = bare(new),
                }
            }
            at += 1;
        } else if line.starts_with("@@") {
            let (hunk, next) = hunk(&lines, at);
            if all.is_empty() {
                all.push(Patch::default());
            }
            if let Some(last) = all.last_mut() {
                last.hunks.push(hunk);
            }
            at = next;
            continue;
        } else if let Some(last) = all.last_mut() {
            if line.starts_with("new file") {
                last.op = EditOp::Add;
            } else if line.starts_with("deleted file") {
                last.op = EditOp::Delete;
            } else if let Some(to) = line.strip_prefix("rename to ") {
                (last.path, last.op) = (unquote(to), EditOp::Move);
            }
        }
        at += 1;
    }
    // 只有加的、删的几行，什么头都没有
    if all.is_empty() {
        let hunks = agent::parse_hunks(text);
        if !hunks.is_empty() {
            all.push(Patch {
                hunks,
                ..Patch::default()
            });
        }
    }
    (all.iter())
        .map(|one| {
            let counts = agent::counts(&one.hunks);
            file_diff(&one.path, one.op, &one.hunks, counts, LINES)
        })
        .collect()
}

/// 第 `at` 行起是文件头的两行（`--- a/x`、`+++ b/x`）：两边的名字。
fn heads<'a>(lines: &[&'a str], at: usize) -> Option<(&'a str, &'a str)> {
    let old = lines[at].strip_prefix("--- ")?;
    let new = lines.get(at + 1)?.strip_prefix("+++ ")?;
    // 名字后面可能跟着制表符和时间
    let name = |text: &'a str| text.split('\t').next().unwrap_or_default().trim();
    Some((name(old), name(new)))
}

/// 去掉 `a/`、`b/`；中文的 git 会加引号、转义，还原。
fn bare(name: &str) -> String {
    let name = unquote(name);
    (name.strip_prefix("a/"))
        .or_else(|| name.strip_prefix("b/"))
        .unwrap_or(&name)
        .to_string()
}

/// `diff --git` 那一行里后一个名字：二进制的、只改了名字的没有别的地方写。
fn new_name(names: &str) -> String {
    // 没改名的两个一样长：名字里有「 b/」也分得对
    let half = names.len() / 2;
    if let (Some(old), Some(new)) = (names.get(..half), names.get(half..))
        && let Some(new) = new.strip_prefix(' ')
        && bare(old) == bare(new)
    {
        return bare(new);
    }
    let split = match names.ends_with('"') {
        true => names.rfind(" \""),
        false => names.rfind(" b/"),
    };
    bare(split.map_or(names, |at| &names[at + 1..]))
}

/// 第 `at` 行起的一段（`@@ -1,4 +1,5 @@`）和它后面是第几行。段头里的行数用来分清「删掉的一行 `-- x`」和
/// 下一个文件的头；行数写错了的（手写的、AI 写的）照样收到下一个头为止。
fn hunk(lines: &[&str], at: usize) -> (Hunk, usize) {
    let mut sides = (lines[at].split_whitespace()).filter_map(|part| {
        let part = part.strip_prefix(['-', '+'])?;
        let mut numbers = part.splitn(2, ',').map(|n| n.parse::<u64>().ok());
        Some((numbers.next()??, numbers.next().flatten().unwrap_or(1)))
    });
    let (old_start, mut old) = sides.next().unwrap_or_default();
    let (new_start, mut new) = sides.next().unwrap_or_default();
    let mut found = Vec::new();
    let mut next = at + 1;
    while let Some(line) = lines.get(next) {
        let over = old == 0 && new == 0;
        let head = line.starts_with("@@") || line.starts_with("diff --git ");
        // `git format-patch` 在末尾写一行「-- 」，下面是版本号
        if head || (over && (line == &"-- " || heads(lines, next).is_some())) {
            break;
        }
        match line.as_bytes().first() {
            Some(b'+') => new = new.saturating_sub(1),
            Some(b'-') => old = old.saturating_sub(1),
            // 「\ No newline at end of file」
            Some(b'\\') => {
                next += 1;
                continue;
            }
            Some(b' ') | None if !over || line.starts_with(' ') => {
                old = old.saturating_sub(1);
                new = new.saturating_sub(1);
            }
            _ => break,
        }
        found.push(match line.is_empty() {
            true => " ".to_string(),
            false => line.to_string(),
        });
        next += 1;
    }
    let hunk = Hunk {
        old_start,
        new_start,
        lines: found,
    };
    (hunk, next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::DiffKind;
    use serde_json::{Value, json};

    fn open(content: Value) -> (Open, Drawn) {
        let mut open = Open::default();
        let chunk = json!({ "view": "k1", "state": "up", "content": content });
        let drawn = open.take(serde_json::from_value(chunk).unwrap());
        (open, drawn)
    }

    #[test]
    fn 放不下先只留图标_再从后往前收_选中的最后才收() {
        let widths = [(80.0, 32.0), (90.0, 32.0), (70.0, 32.0)];
        let fits = |on, room| fit(&widths, on, room, 30.0);
        assert_eq!(fits(None, 240.0), [Fit::Full; 3]);
        assert_eq!(fits(None, 239.0), [Fit::Icon; 3]);
        assert_eq!(fits(Some(1), 239.0), [Fit::Icon, Fit::Full, Fit::Icon]);
        // 收起一个要多一个「更多」
        assert_eq!(fits(Some(1), 153.0), [Fit::Icon, Fit::Full, Fit::Hidden]);
        assert_eq!(fits(Some(1), 151.0), [Fit::Hidden, Fit::Full, Fit::Hidden]);
        assert_eq!(fits(Some(2), 100.0), [Fit::Hidden, Fit::Hidden, Fit::Full]);
        assert_eq!(fits(Some(2), 99.0), [Fit::Hidden, Fit::Hidden, Fit::Icon]);
        assert_eq!(fits(Some(2), 61.0), [Fit::Hidden; 3]);
        assert_eq!(fits(None, 0.0), [Fit::Hidden; 3]);
        assert!(fit(&[], None, 0.0, 30.0).is_empty());
    }

    #[test]
    fn 页面打不开时说明为什么() {
        let plugins = serde_json::from_value(json!({ "plugins": [
            { "name": "off", "state": "disabled" },
            { "name": "moved", "state": "changed" },
            { "name": "bad", "state": "broken", "note": "清单读不了" },
        ]}))
        .unwrap();
        let said = |name: &str| {
            let one = blocked(&plugins, name);
            [one.look, one.title, one.text, one.action]
        };
        assert_eq!(said("off"), ["off", "插件「off」已停用", "", "启用"]);
        assert_eq!(
            said("moved"),
            [
                "changed",
                "插件文件已更改",
                "重新确认后才会运行。",
                "重新确认"
            ]
        );
        assert_eq!(
            said("bad"),
            ["broken", "插件「bad」无法使用", "清单读不了", ""]
        );
        assert_eq!(said("gone"), ["off", "插件「gone」未安装", "", ""]);
    }

    #[test]
    fn 左栏分段_列表里能点的写去哪() {
        let (_, drawn) = open(json!({
            "item": "b",
            "side": [
                { "id": "a", "text": "全部", "detail": "3" },
                { "id": "b", "text": "2.5.0", "group": "进行中", "status": "busy",
                  "children": [{ "text": "构建", "status": "purple" }] },
                { "id": "c", "text": "2.6.0", "group": "进行中" },
                { "id": "d", "text": "2.4.0", "group": "已发布", "url": "https://a.b/" },
            ],
            "blocks": [{ "kind": "list", "items": [
                { "text": "说明", "path": "/a/b.md", "status": "error" },
                { "text": "会话", "session": "t1" },
                { "text": "网页", "url": "https://a.b/" },
                { "text": "只看", "detail": "9 天" },
            ] }],
        }));
        let heads: Vec<&str> = drawn.side.iter().map(|one| one.head.as_str()).collect();
        assert_eq!(heads, ["", "进行中", "", "已发布"]);
        assert_eq!(drawn.side[0].tip, "全部 · 3");
        // 左栏的点了是选它，不去别处
        assert_eq!(drawn.side[3].goes, None);
        let kid = &drawn.side[1].children[0];
        assert_eq!((kid.key.as_str(), kid.status.as_str()), ("b.0", ""));
        let ViewShape::Items { items, none } = &drawn.blocks[0].what else {
            panic!("{drawn:?}");
        };
        assert_eq!(none, "");
        assert_eq!(items[0].tip, "在文件页中打开 /a/b.md");
        assert_eq!(
            (items[0].state.as_str(), items[0].key.as_str()),
            ("错误", ".0.0")
        );
        assert_eq!(items[1].tip, "打开会话");
        assert_eq!(items[2].tip, "https://a.b/");
        assert_eq!(
            (items[3].tip.as_str(), &items[3].goes),
            ("只看 · 9 天", &None)
        );
    }

    #[test]
    fn 各种块写成要画的样子() {
        let (_, drawn) = open(json!({
            "buttons": [{ "id": "drop", "text": "删除", "style": "danger", "confirm": { "title": "删除？" } }],
            "blocks": [
                { "kind": "table", "columns": [{ "name": "名称" }, { "name": "行数", "align": "right" }],
                  "rows": [{ "id": "a", "cells": ["a.rs"], "buttons": [{ "id": "go", "text": "看" }] }] },
                { "kind": "progress", "text": "测试", "done": 3, "total": 8 },
                { "kind": "progress", "text": "等待" },
                { "kind": "later", "text": "新的" },
                { "kind": "later" },
                { "id": "g", "kind": "group", "title": "组", "blocks": [{ "kind": "text", "text": "里面" }] },
            ],
        }));
        let sure = drawn.buttons[0].confirm.as_ref().unwrap();
        assert_eq!(
            (sure.title.as_str(), sure.button.as_str()),
            ("删除？", "删除")
        );
        let ViewShape::Table {
            columns, rows, ops, ..
        } = &drawn.blocks[0].what
        else {
            panic!("{drawn:?}");
        };
        assert_eq!((columns[1].align.as_str(), *ops), ("right", true));
        assert_eq!(rows[0].cells, ["a.rs", ""]);
        assert_eq!(
            drawn.blocks[1].what,
            ViewShape::Progress {
                progress: ViewProgress {
                    text: "测试".into(),
                    count: "3 / 8".into(),
                    percent: Some(37.5)
                }
            }
        );
        let ViewShape::Progress { progress } = &drawn.blocks[2].what else {
            panic!("{drawn:?}");
        };
        assert_eq!((progress.count.as_str(), progress.percent), ("", None));
        // 不认得的写它的字，没有字的不画
        assert_eq!(
            drawn.blocks[3].what,
            ViewShape::Plain {
                text: "新的".into()
            }
        );
        assert_eq!((drawn.blocks.len(), drawn.blocks[4].key.as_str()), (5, "g"));
        // 发给网页的样子：种类和内容在一层
        let sent = json!(drawn.blocks[4]);
        assert_eq!(
            (&sent["kind"], &sent["open"]),
            (&json!("group"), &json!(true))
        );
        assert_eq!(
            sent["blocks"][0],
            json!({ "key": "g.0", "kind": "text", "text": "里面" })
        );
    }

    #[test]
    fn 表单_只有一格的按钮接在后面_提交时查一遍() {
        let field = json!({ "id": "text", "label": "事项", "required": true });
        let add = json!({ "id": "add", "kind": "form", "fields": [field], "submit": "添加" });
        let (open, drawn) = open(json!({ "blocks": [
            { "id": "g", "kind": "group", "title": "组", "blocks": [add] },
            { "id": "tell", "kind": "form", "fields": [{ "id": "on", "kind": "bool" }] },
        ] }));
        let ViewShape::Group { blocks, .. } = &drawn.blocks[0].what else {
            panic!("{drawn:?}");
        };
        let ViewShape::Form {
            id,
            cells,
            submit,
            single,
        } = &blocks[0].what
        else {
            panic!("{blocks:?}");
        };
        assert_eq!(
            (id.as_str(), submit.as_str(), *single),
            ("add", "添加", true)
        );
        assert!(cells[0].required);
        let ViewShape::Form { submit, single, .. } = &drawn.blocks[1].what else {
            panic!("{drawn:?}");
        };
        assert_eq!((submit.as_str(), *single), ("提交", false));
        let typed = |text: &str| BTreeMap::from([("text".to_string(), text.to_string())]);
        assert_eq!(
            open.submit("add", &typed(" ")).unwrap_err(),
            "请填写「事项」"
        );
        assert_eq!(
            json!(open.submit("add", &typed("写文档")).unwrap()),
            json!({ "text": "写文档" })
        );
        assert_eq!(
            open.submit("gone", &typed("x")).unwrap_err(),
            "内容已更新，请重试。"
        );
    }

    #[test]
    fn 重新启动时留着画面_写第几次() {
        let (mut open, _) =
            open(json!({ "title": "甲", "blocks": [{ "kind": "text", "text": "1" }] }));
        let again = json!({ "view": "k1", "state": "restarting", "attempt": 2 });
        let drawn = open.take(serde_json::from_value(again).unwrap());
        assert_eq!((drawn.title.as_str(), drawn.blocks.len()), ("甲", 1));
        assert_eq!((drawn.attempt, drawn.trying.as_str()), (2, "第 2 次尝试"));
        let up =
            json!({ "view": "k1", "state": "up", "content": { "terminal": { "term": "t9" } } });
        let drawn = open.take(serde_json::from_value(up).unwrap());
        assert_eq!((drawn.attempt, drawn.terminal.as_str()), (0, "t9"));
        assert!(drawn.blocks.is_empty());
    }

    /// 各文件的名字、加减行数，和画出来的行（`号 种类 字`）。
    fn told(text: &str) -> Vec<(String, u32, u32, Vec<String>)> {
        (files(text).into_iter())
            .map(|file| {
                let lines = (file.lines.iter())
                    .map(|line| {
                        let mark = match line.kind {
                            DiffKind::Add => "+",
                            DiffKind::Remove => "-",
                            DiffKind::Context => " ",
                            _ => "@",
                        };
                        format!("{}{mark}{}", line.no, line.text)
                    })
                    .collect();
                (file.path, file.added, file.removed, lines)
            })
            .collect()
    }

    #[test]
    fn 对比拆成一个个文件() {
        let two = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@ fn\n 一\n--- 二\n+++ 二\n 三\n\\ No newline at end of file\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+新\n";
        let told_two = told(two);
        assert_eq!(told_two.len(), 2, "{told_two:?}");
        let (path, added, removed, lines) = &told_two[0];
        assert_eq!((path.as_str(), *added, *removed), ("a.txt", 1, 1));
        assert_eq!(lines[1..], ["1 一", "2--- 二", "2+++ 二", "3 三"]);
        let (path, added, _, lines) = &told_two[1];
        assert_eq!((path.as_str(), *added), ("new.txt", 1));
        assert_eq!(lines, &["1+新"]);

        // 只有两行头的，两个文件连着写
        let plain = "--- a/x.txt\t2026-01-01\n+++ b/x.txt\t2026-01-02\n@@ -1 +1 @@\n-旧\n+新\n--- a/y.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-没了\n";
        let names: Vec<(String, u32, u32)> = (told(plain).into_iter())
            .map(|(path, added, removed, _)| (path, added, removed))
            .collect();
        assert_eq!(names, [("x.txt".into(), 1, 1), ("y.txt".into(), 0, 1)]);

        // 行数写少了的也不丢；什么头都没有的当一段
        let short = "--- a/z\n+++ b/z\n@@ -1,1 +1,1 @@\n-a\n+b\n+c\n";
        assert_eq!(told(short)[0].1, 2);
        let none = told("+甲\n-乙\n");
        assert_eq!((none[0].0.as_str(), none[0].1, none[0].2), ("", 1, 1));
        assert!(files("").is_empty());

        // 改了名字的、有空格的
        // 中文名转义过的；改了名、二进制的只有头；名字里有「 b/」的；末尾的签名不算删的
        let patch = concat!(
            "diff --git \"a/\\346\\226\\207.txt\" \"b/\\346\\226\\207.txt\"\nindex 1..2 100644\n",
            "--- \"a/\\346\\226\\207.txt\"\n+++ \"b/\\346\\226\\207.txt\"\n@@ -1 +1 @@\n-一\n+二\n",
            "diff --git \"a/\\346\\226\\207.png\" \"b/\\346\\226\\207.png\"\nindex 1..2 100644\n",
            "Binary files differ\n",
            "diff --git a/old.png \"b/\\346\\226\\207 2.png\"\nsimilarity index 100%\n",
            "rename from old.png\nrename to \"\\346\\226\\207 2.png\"\n",
            "diff --git a/x b/y.bin b/x b/y.bin\nindex 1..2 100644\nBinary files differ\n",
            "diff --git \"a/\\346\\226\\207\" b/doc\nindex 1..2 100644\nBinary files differ\n",
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-1\n+2\n-- \n2.45.0\n",
        );
        let short: Vec<(String, u32, u32)> = (told(patch).into_iter())
            .map(|(name, added, removed, _)| (name, added, removed))
            .collect();
        let says = |name: &str, n: u32| (name.to_string(), n, n);
        assert_eq!(
            short,
            [
                says("文.txt", 1),
                says("文.png", 0),
                says("文 2.png", 0),
                says("x b/y.bin", 0),
                says("doc", 0),
                says("a.txt", 1),
            ]
        );

        let moved = "diff --git a/old name.txt b/new name.txt\nsimilarity index 100%\nrename from old name.txt\nrename to new name.txt\n";
        assert_eq!(told(moved), [("new name.txt".into(), 0, 0, vec![])]);
    }
}
