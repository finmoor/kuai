use std::sync::Mutex as Lock;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// 一台主机：几个仓库、别处报的、有内容的编号。
struct Host {
    projects: Projects,
    home: PathBuf,
    others: Arc<Lock<Vec<(String, Spot)>>>,
    used: Arc<Lock<BTreeSet<String>>>,
    moved: Arc<Lock<Vec<[String; 3]>>>,
    repos: Arc<Lock<Vec<String>>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Host {
    fn new(machine: &str) -> Host {
        static NTH: AtomicUsize = AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, Ordering::Relaxed);
        let name = format!("kuai-projects-{}-{nth}", std::process::id());
        let home = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let (others, used) = (
            Arc::<Lock<Vec<_>>>::default(),
            Arc::<Lock<BTreeSet<_>>>::default(),
        );
        let (moved, repos) = (
            Arc::<Lock<Vec<_>>>::default(),
            Arc::<Lock<Vec<_>>>::default(),
        );
        let around = Around {
            machine: machine.into(),
            repos: Box::new({
                let repos = repos.clone();
                move || repos.locked().clone()
            }),
            others: Box::new({
                let others = others.clone();
                move || others.locked().clone()
            }),
            used: Box::new({
                let used = used.clone();
                move |id| used.locked().contains(id)
            }),
            moved: Box::new({
                let moved = moved.clone();
                move |from, to, machine| moved.locked().push([from, to, machine].map(String::from))
            }),
            changed: Box::new(|| {}),
        };
        Host {
            projects: Projects::load(&home.join(".kuai"), around),
            home,
            others,
            used,
            moved,
            repos,
        }
    }

    /// 建一个仓库、加进清单；`url` 空着的没有远端。
    fn repo(&self, name: &str, url: &str) -> String {
        let dir = self.home.join(name);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        self.url(name, url);
        let dir = dir.to_string_lossy().into_owned();
        self.repos.locked().push(dir.clone());
        dir
    }

    fn url(&self, name: &str, url: &str) {
        let config = match url {
            "" => "[core]\n\tbare = false\n".to_string(),
            url => format!("[remote \"origin\"]\n\turl = {url}\n"),
        };
        std::fs::write(self.home.join(name).join(".git/config"), config).unwrap();
        // 改动的时间可能和上次的一样
        self.projects.seen.locked().clear();
    }

    fn id(&self, dir: &str) -> String {
        self.projects.of(dir).unwrap().id
    }

    /// 各端看到、交回来的那种写法。
    fn told(&self) -> String {
        self.projects.settle(None);
        self.projects.told().remove(0).dir
    }

    fn hears(&self, from: &Host) {
        from.projects.settle(None);
        let machine = from.projects.machine().to_string();
        let told = from.projects.told().into_iter();
        let mut others = self.others.locked();
        others.retain(|(one, _)| *one != machine);
        others.extend(told.map(|spot| (machine.clone(), spot)));
    }
}

const WEB: &str = "git@x.test:me/web.git";

#[test]
fn 工作树算主仓库的_远端从配置里读() {
    let host = Host::new("m1");
    let main = host.repo("main", WEB);
    let tree = host.home.join("tree");
    std::fs::create_dir_all(host.home.join("main/.git/worktrees/tree")).unwrap();
    std::fs::create_dir_all(tree.join("src")).unwrap();
    let link = host.home.join("main/.git/worktrees/tree");
    std::fs::write(tree.join(".git"), format!("gitdir: {}", link.display())).unwrap();
    let found = host.projects.of(&main).unwrap();
    assert_eq!(found.id, project::remote_id("x.test/me/web"));
    assert_eq!((&*found.name, found.own), ("main", false));
    let inside = tree.join("src").to_string_lossy().into_owned();
    assert_eq!(host.projects.of(&inside), Some(found));
    host.repos
        .locked()
        .push(tree.to_string_lossy().into_owned());
    assert_eq!(host.projects.known().len(), 1);
    assert!(host.projects.of(&host.home.to_string_lossy()).is_none());
    // 换地址的规则、别名：主目录里的配置
    let home = host.home.to_string_lossy().into_owned();
    std::fs::create_dir_all(host.home.join(".ssh")).unwrap();
    std::fs::write(
        host.home.join(".ssh/config"),
        "Host work\n  HostName x.test\n",
    )
    .unwrap();
    std::fs::write(
        host.home.join(".gitconfig"),
        "[url \"work:me/\"]\n\tinsteadOf = mine:\n",
    )
    .unwrap();
    let config = "[remote \"origin\"]\n\turl = mine:web\n[branch \"main\"]\n\turl = no\n";
    assert_eq!(address_in(config, &home), "x.test/me/web");
}

#[test]
fn 有内容的编号定住_换远端_搬目录都不变() {
    let (host, other) = (Host::new("m1"), Host::new("m2"));
    let dir = host.repo("web", WEB);
    let id = host.id(&dir);
    // 没有内容的跟着地址
    host.url("web", "https://y.test/me/web");
    assert_ne!(host.id(&dir), id);
    host.url("web", WEB);
    assert_eq!(host.id(&dir), id);
    host.used.locked().insert(id.clone());
    host.url("web", "https://y.test/me/web");
    assert_eq!(host.id(&dir), id);
    // 别的主机照新地址克隆的，认得出是同一个
    let there = other.repo("site", "https://y.test/me/web.git");
    other.hears(&host);
    host.hears(&other);
    assert_ne!(other.id(&there), id);
    assert!(other.projects.of(&there).unwrap().is(&id));
    assert!(host.projects.of(&dir).unwrap().is(&other.id(&there)));
    // 搬了目录
    std::fs::rename(host.home.join("web"), host.home.join("moved")).unwrap();
    let moved = host.home.join("moved").to_string_lossy().into_owned();
    *host.repos.locked() = vec![moved.clone()];
    host.projects.seen.locked().clear();
    assert_eq!(host.id(&moved), id);
}

#[test]
fn 一台上几个目录是同一个地址_各是各的() {
    let (host, other) = (Host::new("m1"), Host::new("m2"));
    let dirs = ["alpha", "beta", "gamma"].map(|name| host.repo(name, WEB));
    let ids: BTreeSet<String> = dirs.iter().map(|dir| host.id(dir)).collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(host.projects.known().len(), 3);
    // 别的主机上只有一个：先当普通的，听说那边有几个以后，照目录名认
    let there = other.repo("Beta", WEB);
    assert_eq!(other.id(&there), project::remote_id("x.test/me/web"));
    other.hears(&host);
    other.projects.settle(None);
    assert_eq!(other.id(&there), host.id(&dirs[1]));
    // 已经有内容的不动；后来又克隆的另算
    let solo = Host::new("m3");
    let first = solo.repo("web", WEB);
    let id = solo.id(&first);
    solo.used.locked().insert(id.clone());
    let second = solo.repo("web-2", WEB);
    assert_ne!(solo.id(&second), id);
    assert_eq!(solo.id(&first), id);
    // 目录名也一样的
    let third = solo.repo("more/web-2", WEB);
    assert_ne!(solo.id(&third), solo.id(&second));
}

#[test]
fn 选了共用就算一个_随时能分开() {
    let (host, other) = (Host::new("m1"), Host::new("m2"));
    let mine = host.repo("notes", "");
    let theirs = other.repo("journal", "");
    host.hears(&other);
    let id = host.id(&mine);
    assert!(host.projects.is_own(&id));
    let there = other.id(&theirs);
    host.projects.join(&id, &there).unwrap();
    let one = host.projects.of(&mine).unwrap();
    assert!(one.is(&there) && !one.own, "和别的主机上的共用了，要同步");
    // 记在账上，那台收下以后也一样
    let rows = host.projects.read_sync().unwrap();
    assert_eq!(rows.len(), 1);
    let put = |to: &Host, item: &Item, from: Option<Fields>, now: Option<Fields>| {
        let step = fr_core::ledger::Step {
            key: item.key.clone(),
            from,
            to: now,
            into: None,
        };
        let swap = Swap {
            step: &step,
            secrets: &BTreeMap::new(),
            fresh: false,
            folded: &|_| None,
            foreign: true,
        };
        to.projects.put_sync(&swap)
    };
    let fields = rows[0].fields.clone();
    assert_eq!(
        put(&other, &rows[0], None, Some(fields.clone()))
            .ok()
            .unwrap(),
        Some(fields.clone())
    );
    assert!(matches!(
        put(&other, &rows[0], None, Some(fields)),
        Err(Held::Moved)
    ));
    other.hears(&host);
    assert!(other.projects.of(&theirs).unwrap().is(&id));
    // 编号本来就不一样：去掉就分开，什么都不用搬
    host.projects.part("m2", &other.told()).unwrap();
    assert!(!host.projects.of(&mine).unwrap().is(&there));
    assert!(host.moved.locked().is_empty());
}

#[test]
fn 自动认出来的也能分开_那台写的跟着过去() {
    let (host, other) = (Host::new("m1"), Host::new("m2"));
    let (mine, theirs) = (host.repo("web", WEB), other.repo("web", WEB));
    host.hears(&other);
    let id = host.id(&mine);
    assert_eq!(id, other.id(&theirs));
    host.projects.part("m2", &other.told()).unwrap();
    let new = project::apart_id(&id, "m2", &other.told());
    assert_eq!(
        *host.moved.locked(),
        [[id.clone(), new.clone(), "m2".into()]]
    );
    assert_eq!(host.id(&mine), id, "自己的不变");
    // 那台收到以后换编号，自己写的也搬
    let item = host.projects.read_sync().unwrap().remove(0);
    let step = fr_core::ledger::Step {
        key: item.key.clone(),
        from: None,
        to: Some(item.fields.clone()),
        into: None,
    };
    let swap = Swap {
        step: &step,
        secrets: &BTreeMap::new(),
        fresh: false,
        folded: &|_| None,
        foreign: true,
    };
    other.used.locked().insert(id.clone());
    other.projects.put_sync(&swap).ok().unwrap();
    assert_eq!(other.id(&theirs), new);
    assert_eq!(*other.moved.locked(), [[id.clone(), new, "m2".into()]]);
    // 分开以后不再自动认；再选一次又合上
    host.hears(&other);
    other.hears(&host);
    assert!(!host.projects.of(&mine).unwrap().is(&other.id(&theirs)));
    host.projects.join(&id, &other.id(&theirs)).unwrap();
    assert!(host.projects.of(&mine).unwrap().is(&other.id(&theirs)));
}
