//! 对话回复里的路径、网址，同电脑版对话页（`fr-chat` 的 `links.rs`）和手机：问过主机确实在的路径
//! 改写成指向 `kuai:` 地址的链接（[`fr_core::md_link`]），点了由界面打开（[`Links::open`]）。网页的
//! 连接在 TypeScript 里，问由界面去问：排行时记下没问过的（[`Linker`]），[`Links::asks`] 给要调的
//! `fs.stat`，问到的交给 [`Links::found`]。
//!
//! - 相对路径从程序的工作目录算，再试仓库根；程序切到了别的工作树的只从那里算；`a/`、`b/` 开头的
//!   去掉再试。不知道仓库根、工作目录的只认绝对路径。
//! - 正在写的那一条先不问：路径可能才写了一半。一轮结束时把问过不在的忘掉（这一轮可能新建了）。
//! - 网络路径（`\\主机\共享`）不问。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use fr_core::md_link;
use fr_core::term_link::{self, Place, Target, network_path, split_absolute};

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
            Target::Url(url) => return Some(LinkOpen::Url { shown, url }),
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

/// 终端一行字里的一个链接（同电脑版终端的 Ctrl+单击）。`start`、`end`：第几个字到第几个字（按字符数，
/// 不含 `end`）。
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct TermLink {
    pub start: usize,
    pub end: usize,
    pub shown: String,
    #[serde(flatten)]
    pub target: TermTarget,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TermTarget {
    Url {
        url: String,
    },
    /// 路径：依次问 `tries`，第一个在的就是（仓库里的 `confine`）；都不在不算链接
    Path {
        path: String,
        line: Option<u32>,
        col: Option<u32>,
        tries: Vec<Try>,
    },
}

/// 终端 `text`（一行字，写满折下去的几行连起来）里的网址、路径。`root`：会话的仓库根（不知道是空的），
/// `cwd`：终端的工作目录，`home`：主机上的主目录。认得出、但算不出在哪的路径不算。
pub fn term_links(text: &str, root: &str, cwd: &str, home: &str) -> Vec<TermLink> {
    let links = Links {
        root: root.to_string(),
        home: home.to_string(),
        ..Links::default()
    };
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let link = (!chars[at].is_whitespace())
            .then(|| term_link::link_at(text, at))
            .flatten()
            .filter(|link| link.span.start <= at && link.span.end > at);
        let Some(link) = link else {
            at += 1;
            continue;
        };
        at = link.span.end;
        let shown: String = chars[link.span.clone()].iter().collect();
        let target = match link.target {
            Target::Url(url) => TermTarget::Url { url },
            Target::Path { path, line, col } => {
                let places = links.places(cwd, "", &path);
                let tries = tries_of(&places, links.base(cwd));
                if tries.is_empty() {
                    continue;
                }
                TermTarget::Path {
                    path,
                    line,
                    col,
                    tries,
                }
            }
        };
        found.push(TermLink {
            start: link.span.start,
            end: link.span.end,
            shown,
            target,
        });
    }
    found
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
        let spots = md_link::scan(text);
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
            Target::Url(_) => true,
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

    /// 终端里的一行：网址、带行号的相对路径（从工作目录、仓库根依次试）；空白、普通字不算。
    #[test]
    fn 终端一行里的网址和路径() {
        let found = term_links(
            "see https://example.com/a and src/main.rs:12 ok",
            "/w/kuai",
            "/w/kuai/crates",
            "/home/u",
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].shown, "https://example.com/a");
        assert_eq!(
            found[0].target,
            TermTarget::Url {
                url: "https://example.com/a".into()
            }
        );
        assert_eq!(found[1].shown, "src/main.rs:12");
        let TermTarget::Path {
            path, line, tries, ..
        } = &found[1].target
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
        // 按字符数：中文在前也对得上
        let found = term_links("看 http://localhost:3000/", "", "", "");
        assert_eq!((found[0].start, found[0].end), (2, 24));
    }
}
