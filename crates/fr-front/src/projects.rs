//! 项目（[`fr_core::store::Workspace`]）在界面上：新建会话的转台、选择列表、「项目目录」、管理页，三端照同一份。
//!
//! - 有起始目录的项目在转台上占一格（一摞，后面露出别的目录的颜色），它的别的目录收起来；要只打开其中一个，在列表里展开
//!   了选。没有起始目录的只用来归类，里面的仓库照旧各摆各的。
//! - 项目不用先建：给一个仓库加目录，它就成了起始目录（[`add`]）。已经归在一类里的，那一类别的目录能一次加进来（[`join`]）。
//! - 只剩起始目录自己了，项目也就没有了（[`remove`]）。

use fr_core::folders::{Brief, Folder};
use fr_core::i18n::tr;
use fr_core::store::{Op, RepoRef, Store, Workspace, new_workspace_id, same_path, unique_name};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::belt::{Tile, faces_of};
use crate::board::RepoView;
use crate::pick::PickItem;

/// 一个目录和项目的关系。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Stand {
    /// 它是哪个项目的起始目录：项目的编号；不是的是空的，下面三样也空着
    pub project: String,
    pub title: String,
    /// 项目里有几个目录，连它自己
    pub dirs: u32,
    /// 别的目录的名称，头两个：方块后面露出来的颜色照它们的
    pub mates: Vec<String>,
    /// 它在别的起始目录的项目里：那个项目的编号
    pub inside: String,
    /// 它归在哪个没有起始目录的项目里（在几个里的取头一个）：那个项目的名称
    pub group: String,
    /// 不是 Git 仓库
    pub plain: bool,
}

impl Stand {
    /// 收在它的项目里，不单独摆。
    pub fn tucked(&self) -> bool {
        !self.inside.is_empty() && self.project.is_empty()
    }
}

/// 目录 `path` 在主机 `store` 上是什么身份。
pub fn stand(store: &Store, path: &str, windows: bool) -> Stand {
    let mut found = Stand::default();
    for one in &store.workspaces {
        let Some(own) = one.folder(path, windows) else {
            continue;
        };
        found.plain |= own.plain;
        if one.start.is_empty() {
            if found.group.is_empty() {
                found.group = one.name.clone();
            }
        } else if same_path(&one.start, path, windows) {
            let folders = one.folders(windows);
            found.project = one.id.clone();
            found.title = one.name.clone();
            found.dirs = folders.len() as u32;
            found.mates = (folders.iter().skip(1).take(2))
                .map(|folder| store.shown_name(&folder.path, windows))
                .collect();
        } else if found.inside.is_empty() {
            found.inside = one.id.clone();
        }
    }
    found
}

/// 以 `path` 为起始目录的项目。
pub fn started<'a>(store: &'a Store, path: &str, windows: bool) -> Option<&'a Workspace> {
    (store.workspaces.iter())
        .find(|one| !one.start.is_empty() && same_path(&one.start, path, windows))
}

// ---------- 选择 ----------

/// 「选择项目或仓库」里的各行：最近用过的（`recent`）在前，没用过的项目在仓库前面。项目下面收着它别的目录
/// （[`PickItem::under`]），单独打开用。`repos` 里的写法（[`RepoView::path`]）就是编号，`key` 把目录换成这种写法；收着的编号
/// 前面带着所在的项目，用 [`picked`] 取。
pub fn places(
    store: &Store,
    repos: &[RepoView],
    recent: &[String],
    windows: bool,
    key: impl Fn(&str) -> String,
) -> Vec<PickItem> {
    let mut tops: Vec<&RepoView> = (repos.iter())
        .filter(|repo| repo.listed && !repo.stand.tucked())
        .collect();
    tops.sort_by_key(|repo| {
        let used = recent.iter().position(|one| *one == repo.path);
        (used.unwrap_or(usize::MAX), repo.stand.project.is_empty())
    });
    let mut items = Vec::new();
    for repo in tops {
        let stand = &repo.stand;
        let project = (store.workspaces.iter())
            .find(|one| !stand.project.is_empty() && one.id == stand.project);
        let Some(project) = project else {
            items.push(PickItem {
                id: repo.path.clone(),
                name: repo.name.clone(),
                note: match stand.group.as_str() {
                    "" => shown_path(&repo.path).to_string(),
                    group => format!("{group} · {}", shown_path(&repo.path)),
                },
                ..PickItem::default()
            });
            continue;
        };
        items.push(PickItem {
            id: repo.path.clone(),
            name: project.name.clone(),
            note: tf!("{n} 个目录", n = stand.dirs),
            words: format!("{} {}", repo.name, project.start),
            ..PickItem::default()
        });
        for folder in project.folders(windows).into_iter().skip(1) {
            items.push(PickItem {
                id: format!("{}{UNDER}{}", repo.path, key(&folder.path)),
                name: store.shown_name(&folder.path, windows),
                note: folder.path.clone(),
                under: repo.path.clone(),
                found: format!("{} · {}", project.name, folder.path),
                ..PickItem::default()
            });
        }
    }
    items
}

/// 收着的那些的编号里，项目和目录之间的
const UNDER: char = '\n';

/// 编号里的目录（[`RepoView::path`] 的写法）。
pub fn picked(id: &str) -> &str {
    id.rsplit(UNDER).next().unwrap_or(id)
}

/// 选着目录 `path` 的，是列表里的哪一行：自己有一行的是那一行，收在项目里的是项目下面的；都不在的就是它自己。
pub fn row_of(items: &[PickItem], path: &str) -> String {
    let found = (items.iter())
        .find(|one| one.id == path)
        .or_else(|| items.iter().find(|one| picked(&one.id) == path));
    found.map_or_else(|| path.to_string(), |one| one.id.clone())
}

/// 写法里可能带着主机（电脑版：`主机\0目录`），只写目录。
fn shown_path(key: &str) -> &str {
    key.rsplit('\0').next().unwrap_or(key)
}

// ---------- 改 ----------

fn put(id: &str, path: &str) -> Op {
    Op::AddToWorkspace {
        id: id.to_string(),
        repo: RepoRef::local(path),
    }
}

/// 给 `path` 加目录 `dirs`，回项目的编号和要发的改动。它还不是起始目录的新建一个项目，名称用它的。
pub fn add(store: &Store, path: &str, dirs: &[String], windows: bool) -> (String, Vec<Op>) {
    let (id, mut ops) = match started(store, path, windows) {
        Some(one) => (one.id.clone(), Vec::new()),
        None => {
            let id = new_workspace_id(store);
            let names = store.workspaces.iter().map(|one| one.name.as_str());
            let name = unique_name(&store.shown_name(path, windows), names);
            let made = Op::AddWorkspace {
                id: id.clone(),
                name,
            };
            (id.clone(), vec![made, put(&id, path), start(&id, path)])
        }
    };
    ops.extend(dirs.iter().map(|dir| put(&id, dir)));
    (id, ops)
}

/// `path` 归在一类里、还没有自己的项目：那一类别的目录能一次全加进来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Join {
    /// 那一类的编号：加进来就是把起始目录设成 `path`（[`start`]），它整个成为项目，名称照旧
    pub id: String,
    /// 「「小工具」中还有 2 个目录」
    pub text: String,
    /// 悬停看有哪些
    pub dirs: Vec<String>,
}

pub fn join(store: &Store, path: &str, windows: bool) -> Option<Join> {
    if started(store, path, windows).is_some() {
        return None;
    }
    let group = (store.workspaces.iter())
        .find(|one| one.start.is_empty() && one.folder(path, windows).is_some())?;
    let dirs: Vec<String> = (group.folders(windows).iter())
        .filter(|folder| !same_path(&folder.path, path, windows))
        .map(|folder| folder.path.clone())
        .collect();
    (!dirs.is_empty()).then(|| Join {
        id: group.id.clone(),
        text: tf!(
            "「{name}」中还有 {n} 个目录",
            name = group.name,
            n = dirs.len()
        ),
        dirs,
    })
}

/// 项目 `id` 的起始目录换成 `path`。
pub fn start(id: &str, path: &str) -> Op {
    Op::StartWorkspace {
        id: id.to_string(),
        path: Some(path.to_string()),
    }
}

/// 项目改名；和别的重了加数字，空的不改。
pub fn rename(store: &Store, id: &str, name: &str) -> Vec<Op> {
    if name.trim().is_empty() {
        return Vec::new();
    }
    let others = (store.workspaces.iter())
        .filter(|one| one.id != id)
        .map(|one| one.name.as_str());
    vec![Op::RenameWorkspace {
        id: id.to_string(),
        name: unique_name(name, others),
    }]
}

/// 目录 `path` 是什么，空着的是去掉。
pub fn about(id: &str, path: &str, text: &str) -> Op {
    Op::AboutInWorkspace {
        id: id.to_string(),
        repo: RepoRef {
            about: text.trim().to_string(),
            ..RepoRef::local(path)
        },
    }
}

/// 从项目 `id` 去掉目录 `path`。有起始目录的项目去掉以后只剩它自己，项目也去掉。
pub fn remove(store: &Store, id: &str, path: &str, windows: bool) -> Vec<Op> {
    let alone = (store.workspaces.iter())
        .find(|one| one.id == id)
        .is_some_and(|one| !one.start.is_empty() && one.folders(windows).len() <= 2);
    vec![match alone {
        true => split(id),
        false => Op::RemoveFromWorkspace {
            id: id.to_string(),
            repo: RepoRef::local(path),
        },
    }]
}

/// 拆散项目：目录和文件不受影响。
pub fn split(id: &str) -> Op {
    Op::RemoveWorkspace { id: id.to_string() }
}

/// 项目 `id` 里的目录 `from` 搬到了 `to`：说明、是不是起始目录照旧。
pub fn moved(store: &Store, id: &str, from: &str, to: &str, windows: bool) -> Vec<Op> {
    let Some(one) = store.workspaces.iter().find(|one| one.id == id) else {
        return Vec::new();
    };
    let mut ops = vec![put(id, to)];
    let words = one.folder(from, windows).map_or("", |own| &own.about);
    if !words.is_empty() {
        ops.push(about(id, to, words));
    }
    if same_path(&one.start, from, windows) {
        ops.push(start(id, to));
    }
    if !same_path(from, to, windows) {
        ops.push(Op::RemoveFromWorkspace {
            id: id.to_string(),
            repo: RepoRef::local(from),
        });
    }
    ops
}

/// 能加进 `path` 的项目的（它还没有项目的是新建）：仓库列表里的，已经在里面的、它自己不列。最近用过的（`recent`）在前。
pub fn candidates(store: &Store, path: &str, recent: &[String], windows: bool) -> Vec<Tile> {
    let one = started(store, path, windows);
    let had = |dir: &str| {
        same_path(dir, path, windows) || one.is_some_and(|one| one.folder(dir, windows).is_some())
    };
    let mut list: Vec<&String> = store.repos.iter().filter(|dir| !had(dir)).collect();
    list.sort_by_key(|dir| {
        let used = recent.iter().position(|one| same_path(one, dir, windows));
        used.unwrap_or(usize::MAX)
    });
    tiles(store, list.into_iter().map(String::as_str), windows)
}

/// 菜单里的一个项目：「查看项目」列在里面的，「添加到项目」列不在里面的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Home {
    pub id: String,
    pub name: String,
    /// 目录在它里面
    pub on: bool,
}

/// 目录 `path` 在哪些项目里，不在哪些里。
pub fn homes(store: &Store, path: &str, windows: bool) -> Vec<Home> {
    (store.workspaces.iter())
        .map(|one| Home {
            id: one.id.clone(),
            name: one.name.clone(),
            on: one.folder(path, windows).is_some(),
        })
        .collect()
}

/// 把 `path` 加进项目 `id`。
pub fn into(id: &str, path: &str) -> Op {
    put(id, path)
}

// ---------- 看 ----------

/// 「项目目录」里的一行。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FolderRow {
    pub path: String,
    pub name: String,
    /// 它是什么；没写的是空的，界面上写目录
    pub about: String,
    pub tile: Tile,
    /// 会话在这里打开
    pub start: bool,
    /// 是 Git 仓库：有分支、改动可看
    pub git: bool,
    /// 目录不在了
    pub missing: bool,
    /// 规则文件太大：「CLAUDE.md 384 KB」；没有的是空的
    pub rules: String,
    /// 套在里面的仓库
    pub nested: Vec<FolderRow>,
}

/// 一个项目有哪些目录。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FolderPanel {
    pub id: String,
    pub name: String,
    /// 起始目录；只用来归类的是空的
    pub start: String,
    /// 起始目录在最前
    pub rows: Vec<FolderRow>,
    /// 「5 个目录 · 3 个子仓库」；子仓库还没读到时只写目录
    pub count: String,
    /// 几个目录不在了
    pub missing: u32,
}

impl FolderPanel {
    /// 里面全部的仓库，连套着的：分支、改动照它们读（`repo.status`）。
    pub fn repos(&self) -> Vec<String> {
        (self.rows.iter())
            .flat_map(|row| std::iter::once(row).chain(&row.nested))
            .filter(|row| row.git && !row.missing)
            .map(|row| row.path.clone())
            .collect()
    }
}

/// 太大的规则文件怎么写。
fn big(folder: &Folder) -> String {
    let rule = folder.rules.iter().max_by_key(|rule| rule.size);
    rule.filter(|rule| rule.big())
        .map(|rule| {
            let name = rule.path.rsplit('/').next().unwrap_or(&rule.path);
            format!("{name} {} KB", rule.size / 1024)
        })
        .unwrap_or_default()
}

/// 方块：颜色照这台主机的仓库列表，和转台上的一样。
fn tiles<'a>(store: &Store, paths: impl Iterator<Item = &'a str>, windows: bool) -> Vec<Tile> {
    let own = |path: &str| (path.to_string(), store.shown_name(path, windows));
    let known: Vec<(String, String)> = store.repos.iter().map(|path| own(path)).collect();
    let asked: Vec<(String, String)> = paths.map(own).collect();
    let more = (asked.iter())
        .filter(|(path, _)| !(known.iter()).any(|(one, _)| same_path(one, path, windows)));
    let all: Vec<(String, String)> = known.iter().chain(more).cloned().collect();
    let faces = faces_of(&all);
    (asked.iter())
        .filter_map(|(path, _)| {
            let face = (faces.iter()).find(|face| same_path(&face.path, path, windows))?;
            Some(Tile {
                path: path.clone(),
                ..face.clone()
            })
        })
        .collect()
}

/// 项目 `id` 的各个目录。`brief` 是主机照盘上看的（[`fr_core::folders::BRIEF`]）；还没读到时先列主机状态里有的。没有这个
/// 项目的是 None。
pub fn panel(store: &Store, id: &str, brief: Option<&Brief>, windows: bool) -> Option<FolderPanel> {
    let one = store.workspaces.iter().find(|one| one.id == id)?;
    let folders = one.folders(windows);
    let read = |path: &str| {
        let brief = brief.filter(|brief| brief.id == id)?;
        (brief.folders.iter()).find(|folder| same_path(&folder.path, path, windows))
    };
    let inner = |path: &str| read(path).map_or(&[][..], |folder| &folder.nested[..]);
    let paths: Vec<&str> = (folders.iter())
        .flat_map(|folder| {
            let nested = inner(&folder.path).iter().map(|one| one.path.as_str());
            std::iter::once(folder.path.as_str()).chain(nested)
        })
        .collect();
    let mut faces = tiles(store, paths.into_iter(), windows).into_iter();
    let mut face = || faces.next().unwrap_or_default();
    let rows: Vec<FolderRow> = (folders.iter())
        .map(|folder| {
            let seen = read(&folder.path);
            FolderRow {
                path: folder.path.clone(),
                name: store.shown_name(&folder.path, windows),
                about: folder.about.clone(),
                tile: face(),
                start: same_path(&folder.path, &one.start, windows),
                git: seen.map_or(!folder.plain, |seen| seen.git),
                missing: seen.is_some_and(|seen| seen.missing),
                rules: seen.map_or_else(String::new, big),
                nested: (inner(&folder.path).iter())
                    .map(|inner| FolderRow {
                        path: inner.path.clone(),
                        name: inner.name.clone(),
                        tile: face(),
                        git: true,
                        rules: big(inner),
                        ..FolderRow::default()
                    })
                    .collect(),
            }
        })
        .collect();
    let nested: usize = rows.iter().map(|row| row.nested.len()).sum();
    let dirs = tf!("{n} 个目录", n = rows.len());
    Some(FolderPanel {
        id: one.id.clone(),
        name: one.name.clone(),
        start: one.start.clone(),
        count: match nested {
            0 => dirs,
            n => format!("{dirs} · {}", tf!("{n} 个子仓库", n = n)),
        },
        missing: rows.iter().filter(|row| row.missing).count() as u32,
        rows,
    })
}

/// 管理页：项目、不在哪个项目里的仓库（登记的写法）。
pub fn split_repos(store: &Store, windows: bool) -> (Vec<String>, Vec<String>) {
    let loose = (store.repos.iter())
        .filter(|path| !(store.workspaces.iter()).any(|one| one.folder(path, windows).is_some()));
    (
        store.workspaces.iter().map(|one| one.id.clone()).collect(),
        loose.cloned().collect(),
    )
}

/// 名称下面那行小字：起始目录在哪；只用来归类的写明。
pub fn note(start: &str) -> String {
    match start {
        "" => tr("未设置起始目录").to_string(),
        start => start.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::folders::Rule;

    fn space(id: &str, name: &str) -> Op {
        Op::AddWorkspace {
            id: id.into(),
            name: name.into(),
        }
    }

    /// `Mochi`（起始目录 docs，别的 server、普通目录 old/app）、只归类的「小工具」（cli、tokens）、不在项目里的 blog。
    fn store() -> Store {
        let mut store = Store::default();
        let ops = [
            space("m", "Mochi"),
            put("m", "/src/server"),
            put("m", "/w/docs"),
            Op::AddToWorkspace {
                id: "m".into(),
                repo: RepoRef {
                    plain: true,
                    ..RepoRef::local("/old/app")
                },
            },
            start("m", "/w/docs"),
            about("m", "/src/server", " 后端 "),
            space("t", "小工具"),
            put("t", "/src/cli"),
            put("t", "/src/tokens"),
            Op::AddRepo {
                path: "/src/blog".into(),
            },
        ];
        store.apply(&ops, false).unwrap();
        store
    }

    fn views(store: &Store) -> Vec<RepoView> {
        (store.repos.iter())
            .map(|path| RepoView {
                path: path.clone(),
                name: store.shown_name(path, false),
                spaces: Vec::new(),
                listed: true,
                stand: stand(store, path, false),
            })
            .collect()
    }

    fn done(store: &mut Store, ops: &[Op]) {
        store.apply(ops, false).unwrap();
    }

    #[test]
    fn 目录的身份() {
        let store = store();
        let docs = stand(&store, "/w/docs", false);
        assert_eq!((&*docs.project, &*docs.title, docs.dirs), ("m", "Mochi", 3));
        assert_eq!(docs.mates, ["server", "app"]);
        assert!(!docs.tucked());
        assert!(stand(&store, "/src/server", false).tucked());
        assert!(stand(&store, "/old/app", false).plain);
        assert_eq!(stand(&store, "/src/cli", false).group, "小工具");
        assert_eq!(stand(&store, "/src/blog", false), Stand::default());
    }

    #[test]
    fn 列表_项目能展开_最近用过的在前_归类的写出名称() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let store = store();
        let items = places(
            &store,
            &views(&store),
            &["/src/blog".into()],
            false,
            str::to_string,
        );
        let rows: Vec<_> = (items.iter())
            .map(|one| (&*one.name, &*one.note, &*one.under))
            .collect();
        assert_eq!(
            rows,
            [
                ("blog", "/src/blog", ""),
                ("Mochi", "3 个目录", ""),
                ("server", "/src/server", "/w/docs"),
                ("app", "/old/app", "/w/docs"),
                ("cli", "小工具 · /src/cli", ""),
                ("tokens", "小工具 · /src/tokens", ""),
            ]
        );
        let names = |query: &str, open: &str| -> Vec<&str> {
            let shown = crate::pick::shown(&items, "", query, open);
            shown.iter().map(|at| &*items[*at as usize].name).collect()
        };
        assert_eq!(names("", ""), ["blog", "Mochi", "cli", "tokens"]);
        assert_eq!(names("", "/w/docs")[1..4], ["Mochi", "server", "app"]);
        // 项目照名称、起始目录搜得到；收着的照它自己的搜
        assert_eq!(names("docs", ""), ["Mochi"]);
        assert_eq!(names("server", ""), ["server"]);
        assert_eq!(names("小工具", ""), ["cli", "tokens"]);
        let server = row_of(&items, "/src/server");
        assert_eq!(
            (picked(&server), items[2].id == server),
            ("/src/server", true)
        );
        assert_eq!(items[2].found, "Mochi · /src/server");
        assert_eq!(row_of(&items, "/w/docs"), "/w/docs");
        assert_eq!(row_of(&items, "/tmp/x"), "/tmp/x");
    }

    #[test]
    fn 加目录就成了项目_去掉的只剩它自己就没有了() {
        let mut store = store();
        let dirs = ["/src/web".to_string()];
        let (id, ops) = add(&store, "/w/docs", &dirs, false);
        assert_eq!((&*id, ops.len()), ("m", 1));
        let (id, ops) = add(&store, "/src/blog", &dirs, false);
        done(&mut store, &ops);
        let made = started(&store, "/src/blog", false).unwrap();
        assert_eq!((&made.id, &*made.name, made.repos.len()), (&id, "blog", 2));
        let gone = remove(&store, &id, "/src/web", false);
        done(&mut store, &gone);
        assert!(started(&store, "/src/blog", false).is_none());
        let fewer = remove(&store, "m", "/old/app", false);
        done(&mut store, &fewer);
        assert_eq!(stand(&store, "/w/docs", false).dirs, 2);
    }

    #[test]
    fn 归在一类里的_那一类整个成为项目() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut store = store();
        let found = join(&store, "/src/cli", false).unwrap();
        assert_eq!(found.text, "「小工具」中还有 1 个目录");
        assert_eq!(found.dirs, ["/src/tokens"]);
        done(&mut store, &[start(&found.id, "/src/cli")]);
        assert_eq!(stand(&store, "/src/cli", false).title, "小工具");
        assert!(join(&store, "/src/cli", false).is_none());
        assert!(join(&store, "/src/blog", false).is_none());
        assert!(join(&store, "/w/docs", false).is_none());
    }

    #[test]
    fn 目录搬走了重新选择_说明和起始目录照旧() {
        let mut store = store();
        let ops = moved(&store, "m", "/src/server", "/new/server", false);
        done(&mut store, &ops);
        let ops = moved(&store, "m", "/w/docs", "/new/docs", false);
        done(&mut store, &ops);
        let one = started(&store, "/new/docs", false).unwrap();
        assert_eq!(one.repos.len(), 3);
        assert_eq!(one.folder("/new/server", false).unwrap().about, "后端");
        assert!(one.folder("/w/docs", false).is_none());
    }

    #[test]
    fn 能加的_已经在里面的不列() {
        let store = store();
        let names = |path: &str, recent: &[String]| -> Vec<String> {
            let found = candidates(&store, path, recent, false);
            found.into_iter().map(|tile| tile.name).collect()
        };
        assert_eq!(names("/w/docs", &[]), ["cli", "tokens", "blog"]);
        let recent = ["/src/blog".to_string()];
        assert_eq!(names("/w/docs", &recent), ["blog", "cli", "tokens"]);
        assert_eq!(names("/src/blog", &[]), ["server", "docs", "cli", "tokens"]);
        let (projects, loose) = split_repos(&store, false);
        assert_eq!(
            (projects.len(), &loose[..]),
            (2, &["/src/blog".to_string()][..])
        );
    }

    #[test]
    fn 各个目录_读到以后补上子仓库和太大的规则文件() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let store = store();
        let plain = panel(&store, "m", None, false).unwrap();
        let rows: Vec<_> = (plain.rows.iter())
            .map(|row| (&*row.name, &*row.about, row.start, row.git))
            .collect();
        assert_eq!(
            rows,
            [
                ("docs", "", true, true),
                ("server", "后端", false, true),
                ("app", "", false, false),
            ]
        );
        assert_eq!(
            (&*plain.count, &*note(&plain.start)),
            ("3 个目录", "/w/docs")
        );
        let folder = |path: &str, name: &str| Folder {
            path: path.into(),
            name: name.into(),
            git: true,
            ..Folder::default()
        };
        let orders = Folder {
            rules: vec![Rule {
                path: "/src/server/plugins/orders/CLAUDE.md".into(),
                size: 393_000,
            }],
            ..folder("/src/server/plugins/orders", "orders")
        };
        let brief = Brief {
            id: "m".into(),
            folders: vec![
                folder("/w/docs", "docs"),
                Folder {
                    nested: vec![orders],
                    ..folder("/src/server", "server")
                },
                Folder {
                    missing: true,
                    git: false,
                    ..folder("/old/app", "app")
                },
            ],
            ..Brief::default()
        };
        let read = panel(&store, "m", Some(&brief), false).unwrap();
        assert_eq!(read.rows[1].nested[0].rules, "CLAUDE.md 383 KB");
        assert_eq!((&*read.count, read.missing), ("3 个目录 · 1 个子仓库", 1));
        assert_eq!(
            read.repos(),
            ["/w/docs", "/src/server", "/src/server/plugins/orders"]
        );
        // 方块的颜色不因为读到了子仓库变
        assert_eq!(read.rows[1].tile, plain.rows[1].tile);
        let loose = panel(&store, "t", None, false).unwrap();
        assert_eq!(note(&loose.start), "未设置起始目录");
        assert!(panel(&store, "gone", None, false).is_none());
    }
}
