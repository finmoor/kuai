use super::*;
use fr_core::store::{Op, RepoRef};

/// 一个临时目录里的项目：文档仓库 `docs` 是起始目录，`src/server` 里套着 `plugins/team/orders`，`old` 不是仓库。
struct Bench {
    home: PathBuf,
    folders: Folders,
    store: Arc<Mutex<Store>>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Bench {
    fn new() -> Bench {
        static NTH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("kuai-folders-{}-{nth}", std::process::id());
        let home = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&home);
        for repo in ["docs", "src/server", "src/server/plugins/team/orders"] {
            std::fs::create_dir_all(home.join(repo).join(".git")).unwrap();
        }
        for dir in ["docs/spec", "old"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let store = Arc::new(Mutex::new(Store::default()));
        let given = store.clone();
        let bench = Bench {
            folders: Folders::new(Box::new(move || given.locked().clone())),
            store,
            home,
        };
        for (file, text) in [
            ("docs/CLAUDE.md", "docs"),
            ("src/server/CLAUDE.md", "server"),
            ("src/server/plugins/team/AGENTS.md", "team"),
            ("src/server/plugins/team/orders/CLAUDE.md", "见 AGENTS.md"),
            ("src/server/plugins/team/orders/AGENTS.md", "orders"),
        ] {
            bench.write(file, text);
        }
        bench.apply(&[Op::AddWorkspace {
            id: "m".into(),
            name: "Mochi".into(),
        }]);
        for (dir, about) in [("docs", ""), ("src/server", "后端"), ("old", "只作参考")] {
            bench.add("m", dir, about);
        }
        bench.begin("m", "docs");
        bench
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.home.join(file), text).unwrap();
    }

    fn at(&self, dir: &str) -> String {
        let path = match dir.is_empty() {
            true => self.home.clone(),
            false => self.home.join(dir),
        };
        path.to_string_lossy().into_owned()
    }

    /// 写进说明、参数的样子。
    fn shown(&self, dir: &str) -> String {
        shown(&self.at(dir))
    }

    fn apply(&self, ops: &[Op]) {
        self.store.locked().apply(ops, cfg!(windows)).unwrap();
    }

    fn add(&self, id: &str, dir: &str, about: &str) {
        let repo = RepoRef {
            about: about.into(),
            ..RepoRef::local(self.at(dir))
        };
        let id = id.to_string();
        self.apply(&[
            Op::AddToWorkspace {
                id: id.clone(),
                repo: repo.clone(),
            },
            Op::AboutInWorkspace { id, repo },
        ]);
    }

    fn begin(&self, id: &str, dir: &str) {
        self.apply(&[Op::StartWorkspace {
            id: id.into(),
            path: Some(self.at(dir)),
        }]);
    }

    fn bound(&self, dir: &str) -> Option<Bound> {
        self.folders.bound(&self.at(dir), "claude")
    }

    /// `git worktree add` 出来的样子。
    fn worktree(&self, main: &str, tree: &str) {
        let name = tree.rsplit('/').next().unwrap();
        let link = self.home.join(main).join(".git/worktrees").join(name);
        std::fs::create_dir_all(&link).unwrap();
        std::fs::write(link.join("commondir"), "../..").unwrap();
        std::fs::create_dir_all(self.home.join(tree)).unwrap();
        self.write(
            &format!("{tree}/.git"),
            &format!("gitdir: {}", link.display()),
        );
    }
}

#[test]
fn 会话开在起始目录里的带上别的目录和说明() {
    let bench = Bench::new();
    let bound = bench.bound("docs").unwrap();
    assert_eq!((&*bound.id, &*bound.name), ("m", "Mochi"));
    assert_eq!(bound.dirs, [bench.shown("src/server"), bench.shown("old")]);
    let lines: Vec<&str> = bound.note.lines().filter(|l| l.contains("- ")).collect();
    let server = bench.shown("src/server");
    assert_eq!(
        lines,
        [
            // 它自己的规则程序会读
            format!(
                "- docs (your working directory, Git): {}.",
                bench.shown("docs")
            ),
            format!("- server (Git): {server}. 后端. Rules: CLAUDE.md"),
            // 从外到里；自己那份只说「见 AGENTS.md」，两个都列
            format!(
                "  - orders (Git, nested): {server}/plugins/team/orders. Rules: {server}/CLAUDE.md, \
                 {server}/plugins/team/AGENTS.md, {server}/plugins/team/orders/CLAUDE.md, \
                 {server}/plugins/team/orders/AGENTS.md"
            ),
            format!(
                "- old (not a Git repository): {}. 只作参考.",
                bench.shown("old")
            ),
        ]
    );
    // 开在子目录里：起始目录自己也在外面
    let deep = bench.bound("docs/spec").unwrap();
    assert_eq!(deep.dirs.len(), 3);
    assert_eq!(deep.dirs[0], bench.shown("docs"));
    // 别家认的文件名在前
    let codex = bench.folders.bound(&bench.at("docs"), "codex").unwrap();
    assert!(
        codex.note.contains("/plugins/team/orders/AGENTS.md\n"),
        "{}",
        codex.note
    );
}

#[test]
fn 单独打开的别的目录_套着的仓库_不算在项目里() {
    let bench = Bench::new();
    for dir in ["src/server", "src/server/plugins/team/orders", "old", ""] {
        assert_eq!(bench.bound(dir), None, "{dir}");
    }
    // 套在起始目录里的仓库
    std::fs::create_dir_all(bench.home.join("docs/site/.git")).unwrap();
    assert_eq!(bench.bound("docs/site"), None);
    // 没选起始目录的只用来归类
    let none = Op::StartWorkspace {
        id: "m".into(),
        path: None,
    };
    bench.apply(&[none]);
    assert_eq!(bench.bound("docs"), None);
}

#[test]
fn 起始目录的工作树也算_写的是工作树() {
    let bench = Bench::new();
    bench.worktree("docs", "trees/cr-1");
    let bound = bench.bound("trees/cr-1").unwrap();
    let here = format!(
        "(your working directory, Git): {}.",
        bench.shown("trees/cr-1")
    );
    assert!(bound.note.contains(&here), "{}", bound.note);
    assert_eq!(bound.dirs, [bench.shown("src/server"), bench.shown("old")]);
    // 起始目录是仓库里的一个子目录：工作树里同一个地方才算
    std::fs::create_dir_all(bench.home.join("src/server/docs")).unwrap();
    bench.add("m", "src/server/docs", "");
    bench.begin("m", "src/server/docs");
    bench.worktree("src/server", "trees/cr-2");
    std::fs::create_dir_all(bench.home.join("trees/cr-2/docs")).unwrap();
    assert!(bench.bound("src/server/docs").is_some());
    assert!(bench.bound("trees/cr-2/docs").is_some());
    assert_eq!(bench.bound("trees/cr-2"), None);
}

#[test]
fn 几个都算的取最里面的_不在了的不带() {
    let bench = Bench::new();
    bench.apply(&[Op::AddWorkspace {
        id: "s".into(),
        name: "Spec".into(),
    }]);
    bench.add("s", "docs/spec", "");
    bench.add("s", "old", "");
    bench.begin("s", "docs/spec");
    assert_eq!(bench.bound("docs/spec").unwrap().id, "s");
    assert_eq!(bench.bound("docs").unwrap().id, "m");
    std::fs::remove_dir_all(bench.home.join("old")).unwrap();
    assert_eq!(bench.bound("docs/spec"), None, "只剩起始目录自己");
    let brief = bench.folders.brief(&Ask {
        id: "s".into(),
        ..Ask::default()
    });
    let seen: Vec<_> = (brief.folders.iter())
        .map(|one| (&*one.name, one.start, one.git, one.missing))
        .collect();
    assert_eq!(
        seen,
        [("spec", true, true, false), ("old", false, false, true)]
    );
    assert!(brief.note.is_empty());
}

#[test]
fn 也在项目里的子仓库只列一次_新克隆的找得到() {
    let bench = Bench::new();
    bench.add("m", "src/server/plugins/team/orders", "订单");
    let note = bench.bound("docs").unwrap().note;
    assert_eq!(note.matches("- orders (").count(), 1, "{note}");
    assert!(note.contains(". 订单. Rules: "), "{note}");
    // 起会话先用记着的；界面来问的时候重新找
    std::fs::create_dir_all(bench.home.join("src/server/plugins/team/stock/.git")).unwrap();
    bench
        .folders
        .seen
        .locked()
        .values_mut()
        .for_each(|(at, _)| {
            if let Some(old) = at.checked_sub(FRESH) {
                *at = old;
            }
        });
    let brief = bench.folders.brief(&Ask {
        cwd: bench.at("docs"),
        ..Ask::default()
    });
    assert!(
        brief.note.contains("- stock (Git, nested)"),
        "{}",
        brief.note
    );
}
