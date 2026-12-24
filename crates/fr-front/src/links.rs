//! 对话回复里的路径、网址，同电脑版对话页（`fr-chat` 的 `links.rs`）和手机：问过主机确实在的路径
//! 改写成指向 `kuai:` 地址的链接（[`fr_core::md_link`]），点了由界面打开（[`Links::open`]）。网页的
//! 连接在 TypeScript 里，问由界面去问：排行时记下没问过的（[`Linker`]），[`Links::asks`] 给要调的
//! `fs.stat`，问到的交给 [`Links::found`]。
//!
//! - 相对路径从程序的工作目录算，再试仓库根；程序切到了别的工作树的只从那里算；`a/`、`b/` 开头的
//!   去掉再试。不知道仓库根、工作目录的只认绝对路径。
//! - 正在写的那一条先不问：路径可能才写了一半。一轮结束时把问过不在的忘掉（这一轮可能新建了）。
//! - 网络路径（`\\主机\共享`）不问。

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use fr_core::link_rule::Rules;
use fr_core::md_link;
use fr_core::term_link::{self, Place, Target, network_path, split_absolute};
use fr_core::term_wrap::{self, Cell, Line, Piece, Screen};

/// 一条回复里最多问这么多个路径（同电脑版）
const PER_ITEM: usize = 40;
/// 比这长的不当路径问（同电脑版）
const PATH_MAX: usize = 400;

/// 问到的一处。
#[derive(Debug, Clone, PartialEq)]
struct Found {
    place: Place,
    dir: bool,
    /// 问的时候的仓库根（`Place::Repo` 相对它）
    root: String,
}

/// 一个对话里的链接状态。
#[derive(Default)]
pub struct Links {
    /// 会话的仓库根（临时会话是它的目录）；不知道是空的，用工作目录
    pub root: String,
    /// 主机上的主目录（`~/…` 的）
    pub home: String,
    /// 在哪台主机上（[`fr_core::offers`] 里的叫法），认它的插件加的链接
    pub host: String,
    /// 仓库的网页首页（`plugin.link.web` 问来的，没有、没问到是空的）
    pub web: String,
    /// 插件加的，排行前换成现在的（[`Links::rule`]）
    rules: Rules,
    /// 改写好的回复：条目 → 那时的长度、改写成的。正在写的不留；认的东西变了就全部重写
    written: RefCell<HashMap<String, (usize, String)>>,
    /// 问过的（回复里的写法）：在哪；不在的是 None
    checked: HashMap<String, Option<Found>>,
    /// 交给界面去问了的：依次试的几处、当时的仓库根
    asking: HashMap<String, (Vec<Place>, String)>,
    /// 排行时记下的、还没交给界面的
    want: Vec<String>,
    /// 上次排行时结束了几轮
    turns: usize,
    /// 上次排行时程序的工作树
    work: String,
    /// 换过几次工作树
    moved: u32,
}

/// 问一个路径在不在：依次调这几个 `fs.stat`，第一个在的就是。答案交给 [`Links::found`]；断了线没问成的
/// 交给 [`Links::missed`]。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct LinkAsk {
    pub path: String,
    pub tries: Vec<Try>,
    /// 问的时候换过几次工作树，原样交回：换过以后才到的答的是原来那个里的，不算
    pub moved: u32,
}

/// `fs.stat` 的参数。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Try {
    pub repo: String,
    pub path: String,
    /// 限在仓库里（仓库里的路径）
    pub confine: bool,
}

/// 点了回复里的链接要做什么。`shown`：认出来的写法（菜单顶上那一行）。
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LinkOpen {
    Url {
        shown: String,
        url: String,
    },
    /// 仓库里的：`path` 相对仓库根 `root`，`/` 分隔
    Repo {
        shown: String,
        root: String,
        path: String,
        line: Option<u32>,
        col: Option<u32>,
        dir: bool,
    },
    /// 仓库外的：绝对路径
    Outside {
        shown: String,
        path: String,
        line: Option<u32>,
        col: Option<u32>,
        dir: bool,
    },
    /// 没问过、问过不在（可能后来有了）：先问（[`Links::ask_now`]），问到了再看一次
    Ask {
        shown: String,
        path: String,
    },
    /// 插件加的、没写网址的：点了交给插件（`plugin.link.open`）。`link` 是 `插件/编号`，`name` 是它的名字
    Rule {
        shown: String,
        link: String,
        name: String,
    },
}

impl Links {
    /// 相对路径从哪算：仓库根（不知道用工作目录）、工作目录。
    fn base<'a>(&'a self, cwd: &'a str) -> &'a str {
        match self.root.is_empty() {
            true => cwd,
            false => &self.root,
        }
    }

    /// 路径 `raw` 可能指的几处，依次试。`cwd`：程序的工作目录；`work`：程序切到的工作树（没切是空的）。
    fn places(&self, cwd: &str, work: &str, raw: &str) -> Vec<Place> {
        if raw.len() > PATH_MAX || network_path(raw) {
            return Vec::new();
        }
        let root = self.base(cwd);
        let home = Some(self.home.as_str()).filter(|home| !home.is_empty());
        let mut tries: Vec<Place> = Vec::new();
        let mut add = |place: Option<Place>| {
            if let Some(place) = place
                && !tries.contains(&place)
            {
                tries.push(place);
            }
        };
        for path in term_link::alternatives(raw) {
            if root.is_empty() {
                // 不知道仓库根、工作目录：只认绝对路径
                add(split_absolute(path).map(|_| Place::Outside(path.to_string())));
                continue;
            }
            if !work.is_empty() {
                add(term_link::resolve_at(root, work, home, path));
                continue;
            }
            if !cwd.is_empty() {
                add(term_link::resolve_at(root, cwd, home, path));
            }
            add(term_link::resolve(root, "", path));
        }
        tries.retain(|place| !matches!(place, Place::Outside(path) if network_path(path)));
        tries
    }

    /// 排行前：又结束了一轮（`turns` 是结束了几轮）时忘掉问过不在的；程序换了工作树，问过的全部重问。
    /// 按结束了几轮算，不看干没干活：一轮很快的，两次排行之间就结束了。
    pub fn settle(&mut self, turns: usize, work: &str) {
        if self.work != work {
            self.work = work.to_string();
            self.moved += 1;
            self.checked.clear();
            self.asking.clear();
            self.written.borrow_mut().clear();
        }
        if turns != self.turns {
            self.checked.retain(|_, found| found.is_some());
            self.turns = turns;
            self.written.borrow_mut().clear();
        }
    }

    /// 排行前：对话里是程序 `program`（编号），插件加的链接照现在的认。
    pub fn rule(&mut self, program: &str) {
        let rules = Rules::of(&self.host, program, &self.web);
        if !rules.same(&self.rules) {
            self.rules = rules;
            self.written.borrow_mut().clear();
        }
    }

    /// 排行时记下的要问的路径。
    pub fn want(&mut self, paths: Vec<String>) {
        for path in paths {
            if !self.want.contains(&path) {
                self.want.push(path);
            }
        }
    }

    fn ask(&mut self, path: String, cwd: &str, work: &str) -> Option<LinkAsk> {
        let places = self.places(cwd, work, &path);
        if places.is_empty() {
            self.checked.insert(path, None);
            return None;
        }
        let root = self.base(cwd).to_string();
        let tries = tries_of(&places, &root);
        self.asking.insert(path.clone(), (places, root));
        Some(LinkAsk {
            path,
            tries,
            moved: self.moved,
        })
    }

    /// 记下的路径交给界面去问（记进 `asking`）。
    pub fn asks(&mut self, cwd: &str, work: &str) -> Vec<LinkAsk> {
        let mut asks = Vec::new();
        for path in std::mem::take(&mut self.want) {
            if self.checked.contains_key(&path) || self.asking.contains_key(&path) {
                continue;
            }
            asks.extend(self.ask(path, cwd, work));
        }
        asks
    }

    /// 点的时候还没问过（问过不在）的路径：现在问。
    pub fn ask_now(&mut self, path: &str, cwd: &str, work: &str) -> Option<LinkAsk> {
        self.checked.remove(path);
        self.ask(path.to_string(), cwd, work)
    }

    /// 问到了：`at` 是 [`LinkAsk::tries`] 里第一个在的（都不在是 None），`moved` 是 [`LinkAsk::moved`]。
    pub fn found(&mut self, path: &str, moved: u32, at: Option<usize>, dir: bool) {
        if moved != self.moved {
            return;
        }
        let Some((places, root)) = self.asking.remove(path) else {
            return;
        };
        let found = at
            .and_then(|at| places.into_iter().nth(at))
            .map(|place| Found { place, dir, root });
        self.checked.insert(path.to_string(), found);
        self.written.borrow_mut().clear();
    }

    /// 断了线没问成：不算不在，下次 [`Links::asks`] 再交给界面。
    pub fn missed(&mut self, path: &str, moved: u32) {
        if moved == self.moved && self.asking.remove(path).is_some() {
            self.want.push(path.to_string());
        }
    }

    /// 点了链接 `url`（回复里改写出来的 `kuai:` 地址，或回复自己写的 Markdown 链接）。别的协议
    /// （`mailto:`）是 None，照浏览器的。
    pub fn open(&self, url: &str) -> Option<LinkOpen> {
        let (shown, target) = md_link::clicked(url)?;
        let (path, line, col) = match target {
            Target::Url(url) | Target::Rule { url: Some(url), .. } => {
                return Some(LinkOpen::Url { shown, url });
            }
            Target::Rule {
                link, url: None, ..
            } => {
                let name = rule_name(&self.host, &link);
                return Some(LinkOpen::Rule { shown, link, name });
            }
            Target::Path { path, line, col } => (path, line, col),
        };
        Some(match self.checked.get(&path) {
            Some(Some(Found { place, dir, root })) => match place {
                Place::Repo(rel) => LinkOpen::Repo {
                    shown,
                    root: root.clone(),
                    path: rel.clone(),
                    line,
                    col,
                    dir: *dir,
                },
                Place::Outside(full) => LinkOpen::Outside {
                    shown,
                    path: full.clone(),
                    line,
                    col,
                    dir: *dir,
                },
            },
            _ => LinkOpen::Ask { shown, path },
        })
    }
}

/// 插件加的链接 `link`（`插件/编号`）叫什么：做完、出错的提示里写。
fn rule_name(host: &str, link: &str) -> String {
    (fr_core::offers::of(host, "link").iter())
        .find(|offer| offer.key() == link)
        .map_or_else(|| link.to_string(), |offer| offer.shown().to_string())
}

/// 插件加的链接 `link`（`插件/编号`）是哪个插件的。
fn plugin_of(link: &str) -> &str {
    link.split('/').next().unwrap_or_default()
}

/// 依次要调的 `fs.stat`：仓库里的限在仓库根 `root` 里。
fn tries_of(places: &[Place], root: &str) -> Vec<Try> {
    places
        .iter()
        .filter_map(|place| match place {
            Place::Repo(rel) => Some(Try {
                repo: root.to_string(),
                path: rel.clone(),
                confine: true,
            }),
            Place::Outside(full) => split_absolute(full).map(|(repo, path)| Try {
                repo,
                path,
                confine: false,
            }),
        })
        .collect()
}

/// 网页终端里的一行字（xterm.js 读出来的）。
#[derive(serde::Deserialize)]
pub struct TermRow {
    pub text: String,
    /// 各个字在第几列；空着的是一个字占一列
    #[serde(default)]
    pub at: Vec<usize>,
    /// 写满了，接着写到下一行
    #[serde(default)]
    pub wraps: bool,
}

/// 网页终端里连着的几行。
pub struct TermRows {
    /// 第一行的行号
    first: i32,
    cols: usize,
    lines: Vec<Line>,
}

impl TermRows {
    pub fn new(first: i32, cols: usize, rows: Vec<TermRow>) -> TermRows {
        let lines = (first..).zip(rows).map(|(row, from)| {
            let chars: Vec<char> = from.text.chars().collect();
            let at = |n: usize| from.at.get(n).copied().unwrap_or(n);
            let cells = chars.iter().enumerate().map(|(n, &ch)| {
                let col = at(n);
                // 到下一个字隔两列的是宽字
                let next = (n + 1..chars.len()).map(at).find(|next| *next > col);
                let wide = !from.at.is_empty() && next.unwrap_or(cols) == col + 2;
                Cell { ch, row, col, wide }
            });
            Line {
                cells: cells.collect(),
                wraps: from.wraps,
            }
        });
        TermRows {
            first,
            cols,
            lines: lines.collect(),
        }
    }

    /// 一截里的字。
    fn cells(&self, piece: &Piece) -> impl Iterator<Item = &Cell> {
        let cells = &self.lines[(piece.row - self.first) as usize].cells;
        let (start, end) = (piece.start, piece.end);
        cells
            .iter()
            .filter(move |cell| (start..=end).contains(&cell.col))
    }
}

impl Screen for TermRows {
    fn cols(&self) -> usize {
        self.cols
    }

    fn rows(&self) -> RangeInclusive<i32> {
        self.first..=self.first + self.lines.len() as i32 - 1
    }

    fn line(&self, row: i32) -> Cow<'_, Line> {
        Cow::Borrowed(&self.lines[(row - self.first) as usize])
    }
}

/// 终端里的一个链接（同电脑版终端的 Ctrl+单击）。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct TermLink {
    /// 在每一行占哪几格，从上到下
    pub pieces: Vec<TermPiece>,
    pub shown: String,
    /// 停在上面时的提示：插件加的写是哪个插件，别的没有
    #[serde(skip_serializing_if = "str::is_empty")]
    pub tip: String,
    /// 依次试的几个写法：路径问过不在的看下一个
    pub targets: Vec<TermTarget>,
}

/// 链接在第 `row` 行占第 `start` 格到第 `end` 格（不含）。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct TermPiece {
    pub row: i32,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TermTarget {
    Url {
        url: String,
    },
    /// 路径：依次问 `tries`，第一个在的就是（仓库里的 `confine`）；都不在不算链接
    Path {
        shown: String,
        path: String,
        line: Option<u32>,
        col: Option<u32>,
        tries: Vec<Try>,
    },
    /// 插件加的、没写网址的，同 [`LinkOpen::Rule`]
    Rule {
        shown: String,
        link: String,
        name: String,
    },
}

/// 终端在哪：里面的相对路径、插件加的链接照它算。
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct TermPlace {
    /// 会话的仓库根（不知道是空的）、工作目录、主机上的主目录
    pub root: String,
    pub cwd: String,
    pub home: String,
    /// 哪台主机、里面是哪家程序（编号，没有是空的）、仓库的网页首页，见 [`Links::host`]
    pub host: String,
    pub program: String,
    pub web: String,
}

/// 终端第 `row` 行上的网址、路径、插件加的，折成几行的连着上下几行认（[`term_wrap::links_at`]，同电脑版）。
/// 画的时候不问在不在：画的是 [`term_wrap::best`]，点了再依次问。认得出、但算不出在哪的路径不算。
pub fn term_links(rows: &TermRows, row: i32, place: &TermPlace) -> Vec<TermLink> {
    if !rows.rows().contains(&row) {
        return Vec::new();
    }
    let rules = Rules::of(&place.host, &place.program, &place.web);
    let cwd = place.cwd.as_str();
    let links = Links {
        root: place.root.clone(),
        home: place.home.clone(),
        ..Links::default()
    };
    let shown = |link: &term_wrap::Found| -> String {
        let cells = link.pieces.iter().flat_map(|piece| rows.cells(piece));
        cells.map(|cell| cell.ch).collect()
    };
    let target = |link: &term_wrap::Found| match &link.target {
        Target::Url(url) | Target::Rule { url: Some(url), .. } => {
            Some(TermTarget::Url { url: url.clone() })
        }
        Target::Rule { link, text, .. } => Some(TermTarget::Rule {
            shown: text.clone(),
            link: link.clone(),
            name: rule_name(&place.host, link),
        }),
        Target::Path { path, line, col } => {
            let tries = tries_of(&links.places(cwd, "", path), links.base(cwd));
            (!tries.is_empty()).then(|| TermTarget::Path {
                shown: shown(link),
                path: path.clone(),
                line: *line,
                col: *col,
                tries,
            })
        }
    };
    let mut all = Vec::new();
    // 前面的链接占到第几格
    let mut taken = 0;
    for cell in &rows.line(row).cells {
        if cell.col < taken || cell.ch.is_whitespace() {
            continue;
        }
        let mut found = term_wrap::links_at(rows, row, cell.col, &rules);
        found.retain(|link| target(link).is_some());
        let Some(best) = term_wrap::best(&found) else {
            continue;
        };
        let pieces: Vec<TermPiece> = (best.pieces.iter())
            .map(|piece| TermPiece {
                row: piece.row,
                start: piece.start,
                end: piece.end + 1 + usize::from(rows.cells(piece).last().is_some_and(|c| c.wide)),
            })
            .collect();
        let here =
            |piece: &&TermPiece| piece.row == row && (piece.start..piece.end).contains(&cell.col);
        let Some(piece) = pieces.iter().find(here) else {
            continue;
        };
        taken = piece.end;
        // 网址、插件加的不问，就是它；路径把几个写法都带上，都不在的轮到插件加的
        let (targets, tip) = match &best.target {
            Target::Url(_) => (target(best).into_iter().collect(), ""),
            Target::Rule { link, .. } => (target(best).into_iter().collect(), plugin_of(link)),
            Target::Path { .. } => (found.iter().filter_map(target).collect(), ""),
        };
        all.push(TermLink {
            pieces,
            shown: shown(best),
            tip: tip.to_string(),
            targets,
        });
    }
    all
}

/// 纯文字拆成的一段。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct TextPiece {
    pub text: String,
    /// 点了要做什么；普通的字没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<LinkOpen>,
    /// 停在上面时的提示，同 [`TermLink::tip`]
    #[serde(skip_serializing_if = "str::is_empty")]
    pub tip: String,
}

/// 提交说明 `text` 拆成一段段，网址、插件加的点得了；路径不认，没处问在不在。`host`、`web` 同
/// [`Links::host`]。
pub fn text_links(text: &str, host: &str, web: &str) -> Vec<TextPiece> {
    let plain = |text: &str| TextPiece {
        text: text.to_string(),
        open: None,
        tip: String::new(),
    };
    let mut out = Vec::new();
    let mut done = 0;
    for spot in md_link::text_links(text, &Rules::of(host, "", web)) {
        let shown = text[spot.range.clone()].to_string();
        let (open, tip) = match spot.target {
            Target::Url(url) => (
                LinkOpen::Url {
                    shown: url.clone(),
                    url,
                },
                String::new(),
            ),
            Target::Rule { link, url, .. } => {
                let tip = plugin_of(&link).to_string();
                let open = match url {
                    Some(url) => LinkOpen::Url {
                        shown: url.clone(),
                        url,
                    },
                    None => LinkOpen::Rule {
                        shown: shown.clone(),
                        name: rule_name(host, &link),
                        link,
                    },
                };
                (open, tip)
            }
            Target::Path { .. } => continue,
        };
        if spot.range.start > done {
            out.push(plain(&text[done..spot.range.start]));
        }
        done = spot.range.end;
        out.push(TextPiece {
            text: shown,
            open: Some(open),
            tip,
        });
    }
    if done < text.len() {
        out.push(plain(&text[done..]));
    }
    out
}

/// 排行时改写回复里的链接，顺手记下没问过的路径。
pub struct Linker<'a> {
    links: &'a Links,
    /// 正在写的那一条（不问）
    writing: Option<&'a str>,
    pub want: RefCell<Vec<String>>,
}

impl<'a> Linker<'a> {
    pub fn new(links: &'a Links, writing: Option<&'a str>) -> Linker<'a> {
        Linker {
            links,
            writing,
            want: RefCell::new(Vec::new()),
        }
    }

    /// 回复 `text`（条目 `key` 的）：问过在的路径、行内代码里的网址、插件加的改写成链接。
    pub fn md(&self, key: &str, text: &str) -> String {
        let writing = self.writing == Some(key);
        if !writing
            && let Some((len, done)) = self.links.written.borrow().get(key)
            && *len == text.len()
        {
            return done.clone();
        }
        let spots = md_link::scan(text, &self.links.rules);
        let checked = &self.links.checked;
        if !writing {
            let mut want = self.want.borrow_mut();
            let mut seen = HashSet::new();
            for spot in &spots {
                if let Target::Path { path, .. } = &spot.target
                    && seen.len() < PER_ITEM
                    && !checked.contains_key(path)
                    && !self.links.asking.contains_key(path)
                    && seen.insert(path.clone())
                {
                    want.push(path.clone());
                }
            }
        }
        let done = md_link::rewrite(text, &spots, |spot| match &spot.target {
            Target::Url(_) | Target::Rule { .. } => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        });
        if !writing {
            let mut written = self.links.written.borrow_mut();
            written.insert(key.to_string(), (text.len(), done.clone()));
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(root: &str) -> Links {
        Links {
            root: root.into(),
            home: "/home/u".into(),
            ..Links::default()
        }
    }

    /// 问过在的变成链接，不在的、没问过的照原样；没问过的记下要问，正在写的那一条不问。
    #[test]
    fn 回复里在的路径变成链接() {
        let mut all = links("/w/kuai");
        all.checked.insert(
            "docs/a.html".into(),
            Some(Found {
                place: Place::Repo("docs/a.html".into()),
                dir: false,
                root: "/w/kuai".into(),
            }),
        );
        all.checked.insert("docs/old.html".into(), None);
        let text = "原型：`docs/a.html`，旧的 `docs/old.html`，说明 docs/spec.md，见 `http://localhost:3000/`。";
        let linker = Linker::new(&all, None);
        assert_eq!(
            linker.md("a", text),
            "原型：[`docs/a.html`](kuai:p:0:0:docs/a.html)，旧的 `docs/old.html`，说明 docs/spec.md，\
             见 [`http://localhost:3000/`](kuai:u:http%3A//localhost%3A3000/)。"
        );
        assert_eq!(linker.want.into_inner(), vec!["docs/spec.md".to_string()]);
        let linker = Linker::new(&all, Some("a"));
        linker.md("a", text);
        assert!(linker.want.into_inner().is_empty());
    }

    /// 相对路径先从工作目录算、再从仓库根算，`a/` 开头的去掉再试；问到第二处在。
    #[test]
    fn 依次试的几处_问到了能打开() {
        let mut all = links("/w/kuai");
        all.want(vec!["a/src/x.rs".into(), "~/notes.md".into()]);
        let asks = all.asks("/w/kuai/web", "");
        let tries = |at: usize| -> Vec<(&str, &str, bool)> {
            (asks[at].tries.iter())
                .map(|one| (one.repo.as_str(), one.path.as_str(), one.confine))
                .collect()
        };
        assert_eq!(
            tries(0),
            vec![
                ("/w/kuai", "web/a/src/x.rs", true),
                ("/w/kuai", "a/src/x.rs", true),
                ("/w/kuai", "web/src/x.rs", true),
                ("/w/kuai", "src/x.rs", true),
            ]
        );
        assert_eq!(tries(1), vec![("/", "home/u/notes.md", false)]);
        // 问着的不再记
        all.want(vec!["a/src/x.rs".into()]);
        assert!(all.asks("/w/kuai/web", "").is_empty());
        all.found("a/src/x.rs", 0, Some(3), false);
        all.found("~/notes.md", 0, Some(0), false);
        let url = md_link::dest(&Target::Path {
            path: "a/src/x.rs".into(),
            line: Some(12),
            col: None,
        });
        assert_eq!(
            all.open(&url),
            Some(LinkOpen::Repo {
                shown: "a/src/x.rs:12".into(),
                root: "/w/kuai".into(),
                path: "src/x.rs".into(),
                line: Some(12),
                col: None,
                dir: false,
            })
        );
        assert!(matches!(
            all.open("kuai:p:0:0:~/notes.md"),
            Some(LinkOpen::Outside { path, .. }) if path == "/home/u/notes.md"
        ));
        // 回复自己写的 Markdown 链接：没问过，先问
        assert_eq!(
            all.open("docs/b.md"),
            Some(LinkOpen::Ask {
                shown: "docs/b.md".into(),
                path: "docs/b.md".into(),
            })
        );
        assert_eq!(all.open("mailto:a@b.c"), None);
    }

    /// 一轮结束忘掉不在的；换了工作树全部重问；不知道仓库根的只认绝对路径；网络路径不问。
    #[test]
    fn 忘掉和重问() {
        let mut all = links("C:\\w\\kuai");
        all.settle(3, "");
        all.want(vec!["x.md".into(), "y.md".into()]);
        all.asks("C:\\w\\kuai", "");
        all.found("x.md", 0, None, false);
        all.found("y.md", 0, Some(0), false);
        all.settle(3, "");
        assert!(all.checked.contains_key("x.md"));
        all.settle(4, "");
        assert!(!all.checked.contains_key("x.md"));
        assert!(all.checked.contains_key("y.md"));
        all.settle(4, "C:\\w\\kuai-wt");
        assert!(all.checked.is_empty());

        // 换以前问的、换了才到的不算
        all.want(vec!["x.md".into()]);
        let old = all.asks("C:\\w\\kuai", "C:\\w\\kuai-wt").remove(0);
        all.settle(4, "C:\\w\\other");
        all.want(vec!["x.md".into()]);
        let new = all.asks("C:\\w\\kuai", "C:\\w\\other").remove(0);
        all.found("x.md", old.moved, Some(0), false);
        assert!(all.checked.is_empty());
        all.missed("x.md", old.moved);
        assert!(all.asks("C:\\w\\kuai", "C:\\w\\other").is_empty());
        // 断了线没问成的，连上再问
        all.missed("x.md", new.moved);
        assert!(all.checked.is_empty());
        let again = all.asks("C:\\w\\kuai", "C:\\w\\other");
        assert_eq!(again, [new]);
        all.found("x.md", again[0].moved, Some(0), false);
        assert!(all.checked["x.md"].is_some());

        let mut none = links("");
        none.want(vec![
            "docs/a.md".into(),
            "C:\\logs\\a.log".into(),
            "\\\\nas\\share\\a.txt".into(),
        ]);
        let asks = none.asks("", "");
        assert_eq!(asks.len(), 1);
        assert_eq!(
            asks[0].tries,
            vec![Try {
                repo: "C:/".into(),
                path: "logs/a.log".into(),
                confine: false,
            }]
        );
        assert_eq!(none.checked.get("docs/a.md"), Some(&None));
    }

    /// 终端里连着的几行，照 xterm.js 读出来的样子。
    fn term_rows(cols: usize, rows: &[&str]) -> TermRows {
        let row = |text: &&str| {
            let wide = |ch: char| ch >= '\u{2e80}';
            let mut col = 0;
            let at = text.chars().map(|ch| {
                col += 1 + usize::from(wide(ch));
                col - 1 - usize::from(wide(ch))
            });
            let mut at: Vec<usize> = at.collect();
            let mut text = text.to_string();
            match text.contains(wide) {
                true => {
                    at.extend(col..cols);
                    text.extend((col..cols).map(|_| ' '));
                }
                false => at.clear(),
            }
            TermRow {
                text,
                at,
                wraps: false,
            }
        };
        TermRows::new(0, cols, rows.iter().map(row).collect())
    }

    /// 主机 `host` 上插件 `tickets` 加的两条：工单号打开网页，提交号交给插件。
    fn hosted(host: &str) {
        let link = |id: &str, name: &str, pattern: &str, url: &str| fr_core::offers::Offer {
            plugin: "tickets".into(),
            id: id.into(),
            name: name.into(),
            what: fr_core::offers::What::Link {
                pattern: pattern.into(),
                url: url.into(),
                programs: Vec::new(),
            },
            ..Default::default()
        };
        let offers = vec![
            link("ticket", "工单", r"\bCORE-\d+\b", "{web}/browse/{0}"),
            link("commit", "提交", r"\b[0-9a-f]{7}\b", ""),
        ];
        let hosted = fr_core::program::Hosted {
            offers,
            ..Default::default()
        };
        fr_core::program::hosted(host, &hosted);
    }

    /// 插件加的：写了网址的点了打开它，没写的交给插件；仓库没有网页的那条不算。认的变了，写好的重写。
    #[test]
    fn 插件加的链接_对话终端提交说明里都认() {
        hosted("链接");
        let mut all = Links {
            host: "链接".into(),
            ..links("/w/kuai")
        };
        let text = "修 CORE-7，提交 `3f9c2ab`。";
        let write = |all: &mut Links| {
            all.rule("claude");
            Linker::new(all, None).md("a", text)
        };
        let commit = "[`3f9c2ab`](kuai:r:tickets/commit:3f9c2ab:)";
        assert_eq!(write(&mut all), format!("修 CORE-7，提交 {commit}。"));
        all.web = "https://git.example/a/b".into();
        let ticket =
            "[CORE-7](kuai:r:tickets/ticket:CORE-7:https%3A//git.example/a/b/browse/CORE-7)";
        assert_eq!(write(&mut all), format!("修 {ticket}，提交 {commit}。"));
        assert_eq!(
            all.open("kuai:r:tickets/commit:3f9c2ab:"),
            Some(LinkOpen::Rule {
                shown: "3f9c2ab".into(),
                link: "tickets/commit".into(),
                name: "提交".into(),
            })
        );

        let place = TermPlace {
            root: "/w/kuai".into(),
            cwd: "/w/kuai".into(),
            host: "链接".into(),
            web: "https://git.example/a/b".into(),
            ..TermPlace::default()
        };
        let rows = term_rows(80, &["CORE-7 3f9c2ab docs/3f9c2ab"]);
        let found = term_links(&rows, 0, &place);
        let url = "https://git.example/a/b/browse/CORE-7";
        let rule = TermTarget::Rule {
            shown: "3f9c2ab".into(),
            link: "tickets/commit".into(),
            name: "提交".into(),
        };
        assert_eq!(found[0].targets, [TermTarget::Url { url: url.into() }]);
        assert_eq!(
            (found[0].tip.as_str(), found[1].tip.as_str()),
            ("tickets", "tickets")
        );
        assert_eq!(found[1].targets, [rule]);

        let pieces = text_links("修 CORE-7\n见 docs/a.md", "链接", "https://git.example/a/b");
        let texts: Vec<&str> = pieces.iter().map(|one| one.text.as_str()).collect();
        assert_eq!(texts, ["修 ", "CORE-7", "\n见 docs/a.md"]);
        assert_eq!(pieces[1].tip, "tickets");
        assert!(pieces[0].open.is_none() && pieces[2].open.is_none());
    }

    /// 改写好的留着用：路径问到了、又结束了一轮才重写。
    #[test]
    fn 改写好的回复留着用() {
        let mut all = links("/w/kuai");
        let text = "见 docs/a.md";
        let write = |all: &mut Links| {
            let linker = Linker::new(all, None);
            let done = linker.md("a", text);
            let want = linker.want.into_inner();
            all.want(want.clone());
            (done, want.len())
        };
        assert_eq!(write(&mut all), (text.to_string(), 1));
        assert_eq!(write(&mut all), (text.to_string(), 0));
        assert_eq!(all.asks("/w/kuai", "").len(), 1);
        all.found("docs/a.md", 0, Some(0), false);
        assert_eq!(write(&mut all).0, "见 [docs/a.md](kuai:p:0:0:docs/a.md)");
        all.found("docs/a.md", 0, None, false);
        all.settle(1, "");
        assert_eq!(write(&mut all).0, "见 [docs/a.md](kuai:p:0:0:docs/a.md)");
    }

    /// 在 `root` 里的终端。
    fn place(root: &str, cwd: &str) -> TermPlace {
        TermPlace {
            root: root.into(),
            cwd: cwd.into(),
            ..TermPlace::default()
        }
    }

    /// 终端里的一行：网址、带行号的相对路径（从工作目录、仓库根依次试）；空白、普通字不算。
    #[test]
    fn 终端一行里的网址和路径() {
        let found = term_links(
            &term_rows(80, &["see https://example.com/a and src/main.rs:12 ok"]),
            0,
            &place("/w/kuai", "/w/kuai/crates"),
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].shown, "https://example.com/a");
        assert_eq!(
            found[0].targets,
            [TermTarget::Url {
                url: "https://example.com/a".into()
            }]
        );
        assert_eq!(found[1].shown, "src/main.rs:12");
        let TermTarget::Path {
            path, line, tries, ..
        } = &found[1].targets[0]
        else {
            panic!("{:?}", found[1]);
        };
        assert_eq!((path.as_str(), *line), ("src/main.rs", Some(12)));
        assert_eq!(tries[0].repo, "/w/kuai");
        assert_eq!(tries[0].path, "crates/src/main.rs");
        assert!(
            tries
                .iter()
                .any(|one| one.path == "src/main.rs" && one.confine)
        );
        // 按格子：中文占两格
        let rows = term_rows(80, &["看 http://localhost:3000/"]);
        let found = term_links(&rows, 0, &TermPlace::default());
        let piece = |row, start, end| TermPiece { row, start, end };
        assert_eq!(found[0].pieces, [piece(0, 3, 25)]);
    }

    /// 表格的格子里折成几行的：在哪一行上看都是整条，占哪几格照每一行的；问不到再试只看这一行的。
    #[test]
    fn 终端表格里折成几行的路径() {
        let rows = term_rows(
            60,
            &[
                "│ (C:/work/kuai/docs/des │ 见 README.md │",
                "│ ign/目录/dir-1.html)   │              │",
            ],
        );
        let piece = |row, start, end| TermPiece { row, start, end };
        let windows = place("C:/work/kuai", "C:/work/kuai");
        for (row, count) in [(0, 2), (1, 1)] {
            let found = term_links(&rows, row, &windows);
            assert_eq!(found.len(), count);
            assert_eq!(found[0].shown, "C:/work/kuai/docs/design/目录/dir-1.html");
            assert_eq!(found[0].pieces, [piece(0, 3, 24), piece(1, 2, 21)]);
            let paths: Vec<&str> = (found[0].targets.iter())
                .map(|target| match target {
                    TermTarget::Path { path, .. } => path.as_str(),
                    TermTarget::Url { url } => url.as_str(),
                    TermTarget::Rule { shown, .. } => shown.as_str(),
                })
                .collect();
            let alone = ["C:/work/kuai/docs/des", "ign/目录/dir-1.html"][row as usize];
            assert_eq!(paths, ["C:/work/kuai/docs/design/目录/dir-1.html", alone]);
        }
        let found = term_links(&rows, 0, &windows);
        assert_eq!(found[1].pieces, [piece(0, 30, 39)]);

        // 正好写满、下一个词换到了下一行：画只看这一行的，点了先试接起来的
        let rows = term_rows(
            60,
            &["│ see docs/design/notes │", "│ for details           │"],
        );
        let unix = place("/w/kuai", "/w/kuai");
        let found = term_links(&rows, 0, &unix);
        assert_eq!(found[0].pieces, [piece(0, 6, 23)]);
        assert_eq!(found[0].targets.len(), 2);
        assert!(term_links(&rows, 1, &unix).is_empty());
        // 不在这几行里
        assert!(term_links(&rows, 2, &unix).is_empty());
    }
}
