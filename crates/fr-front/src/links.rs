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
}

/// 问一个路径在不在：依次调这几个 `fs.stat`，第一个在的就是。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct LinkAsk {
    pub path: String,
    pub tries: Vec<Try>,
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
            self.checked.clear();
            self.asking.clear();
        }
        if turns != self.turns {
            self.checked.retain(|_, found| found.is_some());
            self.turns = turns;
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
        Some(LinkAsk { path, tries })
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

    /// 问到了：`at` 是 [`LinkAsk::tries`] 里第一个在的（都不在是 None）。
    pub fn found(&mut self, path: &str, at: Option<usize>, dir: bool) {
        let Some((places, root)) = self.asking.remove(path) else {
            return;
        };
        let found = at
            .and_then(|at| places.into_iter().nth(at))
            .map(|place| Found { place, dir, root });
        self.checked.insert(path.to_string(), found);
    }

    /// 点了链接 `url`（回复里改写出来的 `kuai:` 地址，或回复自己写的 Markdown 链接）。别的协议
    /// （`mailto:`）是 None，照浏览器的。
    pub fn open(&self, url: &str) -> Option<LinkOpen> {
        let (shown, target) = md_link::clicked(url)?;
        let (path, line, col) = match target {
            Target::Url(url) | Target::Rule { url: Some(url), .. } => {
                return Some(LinkOpen::Url { shown, url });
            }
            Target::Rule { url: None, .. } => return None,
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
}

/// 终端第 `row` 行上的网址、路径，折成几行的连着上下几行认（[`term_wrap::links_at`]，同电脑版）。画的时候
/// 不问在不在：画的是 [`term_wrap::best`]，点了再依次问。`root`：会话的仓库根（不知道是空的），`cwd`：
/// 终端的工作目录，`home`：主机上的主目录。认得出、但算不出在哪的路径不算。
pub fn term_links(rows: &TermRows, row: i32, root: &str, cwd: &str, home: &str) -> Vec<TermLink> {
    if !rows.rows().contains(&row) {
        return Vec::new();
    }
    let links = Links {
        root: root.to_string(),
        home: home.to_string(),
        ..Links::default()
    };
    let shown = |link: &term_wrap::Found| -> String {
        let cells = link.pieces.iter().flat_map(|piece| rows.cells(piece));
        cells.map(|cell| cell.ch).collect()
    };
    let target = |link: &term_wrap::Found| match &link.target {
        Target::Url(url) => Some(TermTarget::Url { url: url.clone() }),
        Target::Rule { url, .. } => url.clone().map(|url| TermTarget::Url { url }),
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
        let mut found = term_wrap::links_at(rows, row, cell.col, Rules::none());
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
        // 网址不问，就是它；路径把几个写法都带上
        let targets = match best.target {
            Target::Url(_) | Target::Rule { .. } => target(best).into_iter().collect(),
            Target::Path { .. } => (found.iter())
                .filter(|link| matches!(link.target, Target::Path { .. }))
                .filter_map(target)
                .collect(),
        };
        all.push(TermLink {
            pieces,
            shown: shown(best),
            targets,
        });
    }
    all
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

    /// 回复 `text`（条目 `key` 的）：问过在的路径、行内代码里的网址改写成链接。
    pub fn md(&self, key: &str, text: &str) -> String {
        let spots = md_link::scan(text, Rules::none());
        let checked = &self.links.checked;
        if self.writing != Some(key) {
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
        md_link::rewrite(text, &spots, |spot| match &spot.target {
            Target::Url(_) | Target::Rule { .. } => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        })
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
        all.found("a/src/x.rs", Some(3), false);
        all.found("~/notes.md", Some(0), false);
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
        all.found("x.md", None, false);
        all.found("y.md", Some(0), false);
        all.settle(3, "");
        assert!(all.checked.contains_key("x.md"));
        all.settle(4, "");
        assert!(!all.checked.contains_key("x.md"));
        assert!(all.checked.contains_key("y.md"));
        all.settle(4, "C:\\w\\kuai-wt");
        assert!(all.checked.is_empty());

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

    /// 终端里的一行：网址、带行号的相对路径（从工作目录、仓库根依次试）；空白、普通字不算。
    #[test]
    fn 终端一行里的网址和路径() {
        let found = term_links(
            &term_rows(80, &["see https://example.com/a and src/main.rs:12 ok"]),
            0,
            "/w/kuai",
            "/w/kuai/crates",
            "/home/u",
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
        let found = term_links(&rows, 0, "", "", "");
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
        for (row, count) in [(0, 2), (1, 1)] {
            let found = term_links(&rows, row, "C:/work/kuai", "C:/work/kuai", "");
            assert_eq!(found.len(), count);
            assert_eq!(found[0].shown, "C:/work/kuai/docs/design/目录/dir-1.html");
            assert_eq!(found[0].pieces, [piece(0, 3, 24), piece(1, 2, 21)]);
            let paths: Vec<&str> = (found[0].targets.iter())
                .map(|target| match target {
                    TermTarget::Path { path, .. } => path.as_str(),
                    TermTarget::Url { url } => url.as_str(),
                })
                .collect();
            let alone = ["C:/work/kuai/docs/des", "ign/目录/dir-1.html"][row as usize];
            assert_eq!(paths, ["C:/work/kuai/docs/design/目录/dir-1.html", alone]);
        }
        let found = term_links(&rows, 0, "C:/work/kuai", "C:/work/kuai", "");
        assert_eq!(found[1].pieces, [piece(0, 30, 39)]);

        // 正好写满、下一个词换到了下一行：画只看这一行的，点了先试接起来的
        let rows = term_rows(
            60,
            &["│ see docs/design/notes │", "│ for details           │"],
        );
        let found = term_links(&rows, 0, "/w/kuai", "/w/kuai", "");
        assert_eq!(found[0].pieces, [piece(0, 6, 23)]);
        assert_eq!(found[0].targets.len(), 2);
        assert!(term_links(&rows, 1, "/w/kuai", "/w/kuai", "").is_empty());
        // 不在这几行里
        assert!(term_links(&rows, 2, "/w/kuai", "/w/kuai", "").is_empty());
    }
}
