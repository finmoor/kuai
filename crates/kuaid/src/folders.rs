//! 项目（[`fr_core::store::Workspace`]）照盘上的样子：会话的目录在哪个项目里，各目录有哪些规则文件、套着哪些仓库。写给 AI
//! 的说明见 [`fr_core::folders`]，起程序时怎么带上见 [`crate::mcp::launch`]。
//!
//! - 会话开在起始目录里才算在项目里（[`find`]）：起始目录的子目录、它的工作树都算；项目里别的目录、套在起始目录里的
//!   仓库单独打开的，只是它自己。
//! - 规则文件：外面几层的也列。会话的目录和它上面几层的，程序自己会读，不列。
//! - 找套着的仓库要走遍目录，大的要几秒：起会话时用记着的，同时在后台重新找。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fr_core::folders::{Ask, Brief, Folder, Rule, note};
use fr_core::store::{Store, Workspace, same_path};

use crate::dirs::shown;
use crate::sync::LockExt as _;

/// 找过套着的仓库，这么久以内不重新找
const FRESH: Duration = Duration::from_secs(10);
/// 比这小的规则文件才看它是不是只说「见另一个文件」
const POINTER: u64 = 2048;

/// 记着的：目录 → 什么时候找的、套着哪些（相对它的路径）
type Seen = Arc<Mutex<HashMap<PathBuf, (Instant, Vec<String>)>>>;

pub struct Folders {
    store: Box<dyn Fn() -> Store + Send + Sync>,
    seen: Seen,
}

/// 起一个会话要带上的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bound {
    pub id: String,
    pub name: String,
    /// 会话的目录以外、要让程序能读写的目录
    pub dirs: Vec<String>,
    pub note: String,
}

static HERE: OnceLock<Arc<Folders>> = OnceLock::new();

pub fn here() -> Option<&'static Arc<Folders>> {
    HERE.get()
}

/// 在后台先把各个项目套着的仓库找好。
pub fn start(folders: Arc<Folders>) {
    let warm = folders.clone();
    let _ = HERE.set(folders);
    std::thread::spawn(move || {
        for one in (warm.store)()
            .workspaces
            .iter()
            .filter(|one| !one.start.is_empty())
        {
            for folder in one.folders(cfg!(windows)) {
                warm.nested(Path::new(&folder.path), true);
            }
        }
    });
}

impl Folders {
    pub fn new(store: Box<dyn Fn() -> Store + Send + Sync>) -> Folders {
        Folders {
            store,
            seen: Seen::default(),
        }
    }

    /// 在 `cwd` 里起 `program` 要带上的；不在项目里、没什么好带的是 None。
    pub fn bound(&self, cwd: &str, program: &str) -> Option<Bound> {
        let store = (self.store)();
        let (one, start) = find(&store, Path::new(cwd))?;
        let folders = self.lay(&store, one, Some((&start, Path::new(cwd))), program, false);
        let note = note(&one.name, &folders);
        if note.is_empty() {
            return None;
        }
        let here = folders.iter().filter(|folder| !folder.missing);
        // 会话开在起始目录的子目录里的，起始目录也在外面
        let dirs = here.filter(|folder| !(folder.start && alike(Path::new(cwd), &start)));
        Some(Bound {
            id: one.id.clone(),
            name: one.name.clone(),
            dirs: dirs.map(|folder| folder.path.clone()).collect(),
            note,
        })
    }

    /// 给界面看的。
    pub fn brief(&self, ask: &Ask) -> Brief {
        let store = (self.store)();
        let found = match ask.id.is_empty() {
            true => find(&store, Path::new(&ask.cwd)),
            false => (store.workspaces.iter())
                .find(|one| one.id == ask.id)
                .map(|one| (one, PathBuf::from(&one.start))),
        };
        let Some((one, start)) = found else {
            return Brief::default();
        };
        let cwd = match ask.cwd.is_empty() {
            true => start.clone(),
            false => PathBuf::from(&ask.cwd),
        };
        let program = match ask.program.as_str() {
            "" => "claude",
            program => program,
        };
        let at = (!one.start.is_empty()).then_some((&*start, &*cwd));
        let folders = self.lay(&store, one, at, program, true);
        Brief {
            id: one.id.clone(),
            name: one.name.clone(),
            note: match one.start.is_empty() {
                true => String::new(),
                false => note(&one.name, &folders),
            },
            folders,
        }
    }

    /// 各个目录现在的样子。`at`：起始目录真正在哪（工作树的换了地方）、会话的目录；`fresh`：套着的仓库重新找。
    fn lay(
        &self,
        store: &Store,
        one: &Workspace,
        at: Option<(&Path, &Path)>,
        program: &str,
        fresh: bool,
    ) -> Vec<Folder> {
        let windows = cfg!(windows);
        let members = one.folders(windows);
        // 一个目录一条线程：几个大仓库挨着找太慢
        std::thread::scope(|scope| {
            let threads: Vec<_> = (members.iter())
                .map(|member| {
                    let start = same_path(&member.path, &one.start, windows);
                    let path = match at {
                        Some((real, _)) if start => real.to_path_buf(),
                        _ => PathBuf::from(&member.path),
                    };
                    let (members, name) = (&members, store.shown_name(&member.path, windows));
                    scope.spawn(move || {
                        let mine = |path: &Path| {
                            (members.iter()).any(|one| alike(Path::new(&one.path), path))
                        };
                        let rules = |path: &Path| rules(path, program, at.map(|(_, cwd)| cwd));
                        let here = shown(&path.to_string_lossy());
                        // 就在这个目录里的只写文件名；套着的要读好几层，都写全
                        let mut own = rules(&path);
                        for rule in &mut own {
                            let name = rule.path.strip_prefix(&here);
                            let name = name.and_then(|rest| rest.strip_prefix('/'));
                            if let Some(name) = name.filter(|name| !name.contains('/')) {
                                rule.path = name.to_string();
                            }
                        }
                        let mut folder = Folder {
                            name,
                            about: member.about.clone(),
                            start,
                            git: root_of(&path).is_some(),
                            missing: !path.is_dir(),
                            rules: own,
                            path: here,
                            nested: Vec::new(),
                        };
                        // 自己也在项目里的单独列着，不再算套着的
                        for inner in self.nested(&path, fresh) {
                            let inner = path.join(inner);
                            if !mine(&inner) {
                                let path = shown(&inner.to_string_lossy());
                                folder.nested.push(Folder {
                                    name: store.shown_name(&path, windows),
                                    git: true,
                                    rules: rules(&inner),
                                    path,
                                    ..Folder::default()
                                });
                            }
                        }
                        folder
                    })
                })
                .collect();
            (threads.into_iter())
                .filter_map(|thread| thread.join().ok())
                .collect()
        })
    }

    /// `dir` 里套着哪些仓库。`fresh`：不要太旧的；不然有记着的就用，旧了在后台重新找。
    fn nested(&self, dir: &Path, fresh: bool) -> Vec<String> {
        let kept = self.seen.locked().get(dir).cloned();
        match kept {
            Some((at, found)) if at.elapsed() < FRESH => found,
            Some((_, found)) if !fresh => {
                let (seen, dir) = (self.seen.clone(), dir.to_path_buf());
                std::thread::spawn(move || look(&seen, &dir));
                found
            }
            _ => look(&self.seen, dir),
        }
    }
}

fn look(seen: &Seen, dir: &Path) -> Vec<String> {
    let found = fr_core::files::find_repos(&dir.to_string_lossy()).unwrap_or_default();
    // 它自己的工作树不是另一个仓库
    let repos: Vec<String> = (found.repos.into_iter())
        .filter(|one| !found.worktrees.contains(one))
        .collect();
    let kept = (Instant::now(), repos.clone());
    seen.locked().insert(dir.to_path_buf(), kept);
    repos
}

/// `cwd` 在哪个项目的起始目录里，起始目录真正在哪。几个都算的取最里面的。
fn find<'a>(store: &'a Store, cwd: &Path) -> Option<(&'a Workspace, PathBuf)> {
    let root = root_of(cwd);
    let same = |a: Option<&Path>, b: Option<&Path>| match (a, b) {
        (Some(a), Some(b)) => alike(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    let found = (store.workspaces.iter()).filter(|one| !one.start.is_empty());
    let found = found.filter_map(|one| {
        let start = Path::new(&one.start);
        let home = root_of(start);
        if inside(cwd, start).is_some() && same(root, home) {
            return Some((one, start.to_path_buf()));
        }
        // 起始目录所在仓库的工作树
        let main = crate::about::main_repo(root?)?;
        if !alike(&main, home?) {
            return None;
        }
        let start = match inside(start, home?)? {
            rest if rest.as_os_str().is_empty() => root?.to_path_buf(),
            rest => root?.join(rest),
        };
        inside(cwd, &start)?;
        Some((one, start))
    });
    found.max_by_key(|(_, start)| start.components().count())
}

/// `dir` 所在仓库（工作树）的根。
fn root_of(dir: &Path) -> Option<&Path> {
    dir.ancestors().find(|dir| dir.join(".git").exists())
}

/// Windows 上不分大小写。
fn part(part: std::path::Component) -> String {
    let text = part.as_os_str().to_string_lossy();
    match cfg!(windows) {
        true => text.to_lowercase().replace('/', "\\"),
        false => text.into_owned(),
    }
}

/// `dir` 就是 `base` 或者在它里面：剩下的那一截。
fn inside(dir: &Path, base: &Path) -> Option<PathBuf> {
    let mut rest = dir.components();
    for one in base.components() {
        if part(rest.next()?) != part(one) {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

fn alike(a: &Path, b: &Path) -> bool {
    inside(a, b).is_some_and(|rest| rest.as_os_str().is_empty())
}

/// 动 `dir` 里的文件以前要读的，从外到里：它所在的仓库（套着的从最外面那个算起）到它自己。会话的目录 `cwd` 和它上面
/// 几层的程序自己会读。
fn rules(dir: &Path, program: &str, cwd: Option<&Path>) -> Vec<Rule> {
    let top = dir.ancestors().filter(|dir| dir.join(".git").exists());
    let top = top.last().unwrap_or(dir);
    let layers: Vec<&Path> = (dir.ancestors())
        .take_while(|one| one.starts_with(top))
        .filter(|one| cwd.is_none_or(|cwd| inside(cwd, one).is_none()))
        .collect();
    (layers.into_iter().rev())
        .flat_map(|dir| rules_in(dir, program))
        .collect()
}

/// 就放在 `dir` 里的：照这家认的先后取一个；它只说「见另一个文件」的，那个也算。
fn rules_in(dir: &Path, program: &str) -> Vec<Rule> {
    let names = crate::about::rule_names(program);
    let size = |name: &str| {
        let meta = std::fs::metadata(dir.join(name)).ok()?;
        meta.is_file().then(|| meta.len())
    };
    let rule = |name: &str, size: u64| Rule {
        path: shown(&dir.join(name).to_string_lossy()),
        size,
    };
    let Some((first, len)) = names.iter().find_map(|name| Some((*name, size(name)?))) else {
        return Vec::new();
    };
    let mut found = vec![rule(first, len)];
    if len < POINTER
        && let Ok(text) = std::fs::read_to_string(dir.join(first))
    {
        let other = (names.iter())
            .filter(|name| **name != first && text.contains(**name))
            .find_map(|name| Some((*name, size(name)?)));
        found.extend(other.map(|(name, size)| rule(name, size)));
    }
    found
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
