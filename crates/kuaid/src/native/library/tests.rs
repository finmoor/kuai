use super::*;
use crate::native::installed::Installed;
use fr_core::plugins::State;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        tree::remove(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("kuaid-library-{name}-{}", std::process::id()));
    tree::remove(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// 放插件库的仓库。
struct Repo(PathBuf);

impl Repo {
    /// `crlf`：照 Windows 上的 `core.autocrlf`，工作区里是 CRLF，存进去是 LF。`partial`：认不认 `--filter`。
    fn new(dir: PathBuf, crlf: bool, partial: bool) -> Repo {
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        for (name, value) in [
            ("core.autocrlf", crlf.to_string()),
            ("core.safecrlf", "false".to_string()),
            ("uploadpack.allowFilter", partial.to_string()),
            ("user.name", "a".to_string()),
            ("user.email", "a@example.com".to_string()),
            ("commit.gpgSign", "false".to_string()),
        ] {
            repo.git(&["config", name, &value]);
        }
        repo
    }

    fn git(&self, args: &[&str]) {
        git(&self.0, READ, args, &[]).unwrap_or_else(|err| panic!("git {args:?}：{err}"));
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// 一个插件：`eol` 是工作区里的行尾。
    fn plugin(&self, name: &str, version: &str, more: &str, eol: &str) {
        let at = |file: &str| format!("{}/{name}/{file}", library::PLUGINS);
        let text = |text: &str| text.replace('\n', eol);
        let head =
            format!("name = \"{name}\"\nversion = \"{version}\"\nrun = [\"node\", \"main.js\"]\n");
        let about = "about = \"打招呼\"\nabout_en = \"Says hello\"\n";
        let manifest = format!("protocol = {}\n{head}{about}{more}", fr_plugin::PROTOCOL);
        self.write(&at("plugin.toml"), &text(&manifest));
        self.write(&at("main.js"), &text(&format!("// {version}\n// 第二行\n")));
        self.write(&at("raw.bin"), "\0\r\n\0\n");
        self.write(&at("README.md"), &text("用法\n\n第二段\n"));
        self.write(
            &at(CHANGES),
            &text(&format!("## {version} · 2026-12-22\n\n- 改动\n")),
        );
    }

    fn index(&self) -> String {
        let (path, text) = generate(&self.0).unwrap();
        std::fs::write(path, &text).unwrap();
        text
    }

    fn commit(&self) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "-m", "x"]);
    }

    fn url(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

const HELLO: &str = "[[command]]\nid = \"hello\"\nname = \"打招呼\"\nwhere = [\"session\"]\n";

fn open(root: &Path, url: &str) -> Library {
    let library = Library::default();
    library.load_from(root.to_path_buf(), url);
    library
}

fn names(listing: &Listing) -> Vec<&str> {
    let plugins = listing.plugins.iter();
    plugins.map(|one| one.item.name.as_str()).collect()
}

fn listed(library: &Library, query: &str, refresh: bool) -> Listing {
    let query = query.to_string();
    library.list(&library::ListAsk { query, refresh })
}

/// 两边的行尾不一样，生成的目录、装下来的东西都一样。
#[test]
fn 列出_介绍_装下来的和目录对得上_不管行尾() {
    let dir = scratch("eol");
    let windows = Repo::new(dir.0.join("windows"), true, true);
    let linux = Repo::new(dir.0.join("linux"), false, false);
    for (repo, eol) in [(&windows, "\r\n"), (&linux, "\n")] {
        repo.plugin("hello", "1.0.0", HELLO, eol);
        repo.plugin("other", "1.2.0", HELLO, eol);
        // 插件自己要的行尾：在各台机器上写出来不一样，装下来的不听它的
        repo.write(
            "plugins/extra/other/.gitattributes",
            &format!("*.js text eol=crlf{eol}"),
        );
    }
    let text = windows.index();
    assert_eq!(text, linux.index());
    for repo in [&windows, &linux] {
        repo.commit();
        let library = open(&repo.0.join("../home"), &repo.url());
        let all = listed(&library, "", false);
        assert_eq!(
            (names(&all), all.error.as_str()),
            (vec!["hello", "other"], "")
        );
        assert_eq!(names(&listed(&library, "OTHER", false)), ["other"]);
        assert!(listed(&library, "没有的", false).plugins.is_empty());
        assert_eq!(all.plugins[1].item.version, "1.2.0");
        assert_eq!(all.plugins[1].item.updated, "2026-12-22");
        assert_eq!(all.plugins[1].blocked, "");

        let intro = library.intro("other").unwrap().unwrap();
        assert_eq!(intro.readme, "用法\n\n第二段\n");
        assert_eq!(intro.changes[0].version, "1.2.0");
        assert_eq!(intro.changes[0].items, ["改动"]);
        assert!(library.intro("nothing").is_none());

        let shelf = library.holding("other").unwrap();
        let staged = (shelf.take(shelf.find("other").unwrap(), &dir.0)).unwrap();
        let read = |name: &str| std::fs::read_to_string(staged.dir().join(name)).unwrap();
        assert_eq!(read("main.js"), "// 1.2.0\n// 第二行\n");
        assert_eq!(read("raw.bin"), "\0\r\n\0\n");
    }
}

#[test]
fn 仓库又变了_装的还是读目录时的那个提交() {
    for partial in [true, false] {
        let dir = scratch(&format!("moved-{partial}"));
        let repo = Repo::new(dir.0.join("repo"), false, partial);
        repo.plugin("hello", "1.0.0", HELLO, "\n");
        repo.index();
        repo.commit();
        let library = open(&dir.0.join("home"), &repo.url());
        let shelf = library.holding("hello").unwrap();

        repo.plugin("hello", "2.0.0", HELLO, "\n");
        repo.index();
        repo.commit();
        assert_eq!(
            library.intro("hello").unwrap().unwrap().changes[0].version,
            "1.0.0"
        );
        let staged = (shelf.take(shelf.find("hello").unwrap(), &dir.0)).unwrap();
        let main = std::fs::read_to_string(staged.dir().join("main.js")).unwrap();
        assert!(main.starts_with("// 1.0.0"), "{main}");
        // 没旧的不自己去读，要它读才读
        assert_eq!(listed(&library, "", false).plugins[0].item.version, "1.0.0");
        assert_eq!(listed(&library, "", true).plugins[0].item.version, "2.0.0");
        // 刚加进去的：目录里没有，再读一遍
        repo.plugin("fresh", "1.0.0", HELLO, "\n");
        repo.index();
        repo.commit();
        assert!(library.holding("fresh").is_ok());
        let err = library.holding("nothing").err().unwrap();
        assert!(err.contains("nothing"), "{err}");
    }
}

#[test]
fn 读不到的用上次的并说明_重启接着用_换了地方的不用() {
    let dir = scratch("offline");
    let home = dir.0.join("home");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    // 一次都没读成过
    let library = open(&home, &repo.url());
    let none = listed(&library, "", false);
    assert!(none.plugins.is_empty() && none.fetched == 0 && !none.error.is_empty());

    repo.plugin("hello", "1.0.0", HELLO, "\n");
    repo.index();
    repo.commit();
    // 刚没读成，过一会儿才自己再读
    assert!(!listed(&library, "", false).error.is_empty());
    let first = listed(&library, "", true);
    assert_eq!((names(&first), first.error.as_str()), (vec!["hello"], ""));

    let moved = dir.0.join("moved");
    std::fs::rename(&repo.0, &moved).unwrap();
    let kept = listed(&library, "", true);
    assert_eq!((names(&kept), kept.fetched), (vec!["hello"], first.fetched));
    assert!(!kept.error.is_empty());
    drop(library);

    // 重启：没旧就不去读；取到一半的、换下来的清掉
    std::fs::create_dir_all(home.join("half/git")).unwrap();
    let library = open(&home, &repo.url());
    let again = listed(&library, "", false);
    assert_eq!((names(&again), again.error.as_str()), (vec!["hello"], ""));
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
    drop(library);
    let library = open(&home, &moved.to_string_lossy());
    assert!(library.now.locked().is_none());
}

#[test]
fn 对不上的不装_协议种类系统不合的写明() {
    let dir = scratch("blocked");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    for name in ["wrong", "newer", "kind", "elsewhere", "fine"] {
        repo.plugin(name, "1.0.0", HELLO, "\n");
    }
    let mut index: Index = serde_json::from_str(&repo.index()).unwrap();
    for item in &mut index.plugins {
        match item.name.as_str() {
            "wrong" => item.digest = "0".repeat(64),
            "newer" => item.protocol += 1,
            "kind" => item.offers[0].kind = "teleport".to_string(),
            "elsewhere" => {
                let others = ["windows", "linux", "macos"].iter();
                let others = others.filter(|os| **os != Os::here().id());
                item.os = others.map(|os| os.to_string()).collect();
            }
            _ => {}
        }
    }
    // 名字能跑出目录的不要
    let mut evil = index.plugins[0].clone();
    evil.name = "../evil".to_string();
    index.plugins.push(evil);
    std::fs::write(repo.0.join(INDEX), serde_json::to_string(&index).unwrap()).unwrap();
    repo.commit();

    let library = open(&dir.0.join("home"), &repo.url());
    let all = listed(&library, "", false);
    assert_eq!(all.plugins.len(), 5);
    let store = Installed::default();
    store.load(dir.0.join("installed"));
    for one in &all.plugins {
        let name = one.item.name.as_str();
        let shelf = library.holding(name).unwrap();
        let done = store.add_shelved(name, &shelf, &|_| false);
        match name {
            "fine" => assert_eq!((one.blocked.as_str(), done), ("", Ok(()))),
            "wrong" => assert!(one.blocked.is_empty() && done.is_err(), "{done:?}"),
            _ => assert_eq!(done, Err(one.blocked.clone()), "{name}"),
        }
        assert_eq!(store.one(name).is_some(), name == "fine");
    }
}

#[test]
fn 装的_有没有新版比目录里的_不比仓库的提交() {
    let dir = scratch("update");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    repo.plugin("hello", "1.0.0", HELLO, "\n");
    repo.plugin("other", "1.0.0", HELLO, "\n");
    repo.index();
    repo.commit();
    let library = open(&dir.0.join("home"), &repo.url());
    let store = Installed::default();
    store.load(dir.0.join("installed"));
    (store.add_shelved("hello", &library.holding("hello").unwrap(), &|_| false)).unwrap();
    let found = store.one("hello").unwrap();
    assert!(found.store && found.state == State::Unconfirmed);
    let twice = store.add_shelved("hello", &library.holding("hello").unwrap(), &|_| false);
    assert!(twice.unwrap_err().contains("kuai plugin update hello"));

    let latest = || match library.read(true) {
        (_, err) if !err.is_empty() => Err(err),
        (shelf, _) => Ok(shelf.unwrap()),
    };
    let newer = || {
        store.check_updates(&|_| String::new(), &latest);
        store.one("hello").unwrap().newer
    };
    // 仓库里别的地方变了
    repo.write("别处.txt", "x");
    repo.commit();
    assert_eq!(newer(), None);
    // 内容变了、版本没变
    repo.write("plugins/extra/hello/more.txt", "x");
    repo.index();
    repo.commit();
    assert_eq!(newer().as_deref(), Some(""));

    repo.plugin("hello", "1.1.0", HELLO, "\n");
    repo.index();
    repo.commit();
    // 目录读回来了就看得到，不用另外检查；装着的是新的了就不提
    store.check_shelf(&latest().unwrap());
    assert_eq!(store.one("hello").unwrap().newer.as_deref(), Some("1.1.0"));
    assert_eq!(newer().as_deref(), Some("1.1.0"));
    let staged = store.fetch_again("hello", "", &latest).unwrap();
    store.swap("hello", staged).unwrap();
    store.check_shelf(&latest().unwrap());
    assert_eq!(store.one("hello").unwrap().newer, None);
    assert_eq!(newer(), None);
    let main = std::fs::read_to_string(store.one("hello").unwrap().dir.join("main.js")).unwrap();
    assert!(main.starts_with("// 1.1.0"), "{main}");

    // 从目录里去掉了：不提，更新时写明
    tree::remove(&repo.0.join("plugins/extra/hello"));
    repo.index();
    repo.commit();
    assert_eq!(newer(), None);
    let gone = store.fetch_again("hello", "", &latest).err().unwrap();
    assert!(gone.contains("hello"), "{gone}");
}

/// 检查更新要一会儿：中途目录又读过一遍、插件更新好了，拿着旧的看出来的不算。
#[test]
fn 检查更新时目录读过更新的_插件更新好了_旧的结果不算() {
    let dir = scratch("late");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    let library = open(&dir.0.join("home"), &repo.url());
    let shelf = |version: &str| {
        repo.plugin("hello", version, HELLO, "\n");
        repo.index();
        repo.commit();
        library.read(true).0.unwrap()
    };
    let store = Installed::default();
    store.load(dir.0.join("installed"));
    let old = shelf("1.0.0");
    store.add_shelved("hello", &old, &|_| false).unwrap();
    let new = shelf("1.1.0");
    assert!(old.fetched() < new.fetched());

    let newer = || store.one("hello").unwrap().newer;
    let meanwhile = || {
        store.check_shelf(&new);
        Ok(old.clone())
    };
    store.check_updates(&|_| String::new(), &meanwhile);
    assert_eq!(newer().as_deref(), Some("1.1.0"));
    store.check_shelf(&old);
    assert_eq!(newer().as_deref(), Some("1.1.0"));

    let updated = || {
        let staged = store.fetch_again("hello", "", &|| Ok(new.clone())).unwrap();
        store.swap("hello", staged).unwrap();
        Ok(new.clone())
    };
    store.check_updates(&|_| String::new(), &updated);
    assert_eq!(newer(), None);
}

/// 要求重读时别人正读着、是早就开始的：它读到的可能是变之前的，等它完了自己再读。
#[test]
fn 要求重读_等到的是早就开始的_再读一遍() {
    let dir = scratch("again");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    let commit = |version: &str| {
        repo.plugin("hello", version, HELLO, "\n");
        repo.index();
        repo.commit();
    };
    commit("1.0.0");
    let library = open(&dir.0.join("home"), &repo.url());
    let before = Instant::now();
    library.read(true);
    // 记的是什么时候开始读的
    let (started, _) = library.last.locked().clone().unwrap();
    assert!(started - before < before.elapsed() / 2);

    let reading = library.reading.locked();
    commit("1.1.0");
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| library.read(true).0.unwrap());
        std::thread::sleep(Duration::from_millis(100));
        drop(reading);
        let shelf = asked.join().unwrap();
        assert_eq!(shelf.find("hello").unwrap().version, "1.1.0");
    });
}

#[test]
fn 写得不对的生成不了目录() {
    let dir = scratch("bad");
    let repo = Repo::new(dir.0.join("repo"), false, true);
    let fails = |what: &str| {
        let err = generate(&repo.0).err().unwrap();
        assert!(err.contains(what), "{err}");
    };
    repo.plugin("hello", "1.0.0", HELLO, "\n");
    repo.write(
        "plugins/extra/hello/CHANGELOG.md",
        "## 0.9.0 · 2026-12-01\n\n- x\n",
    );
    fails("0.9.0");
    std::fs::remove_file(repo.0.join("plugins/extra/hello/CHANGELOG.md")).unwrap();
    fails("CHANGELOG.md");
    repo.plugin("hello", "1.0.0", HELLO, "\n");
    // 目录名不一样，清单里的名字一样
    repo.plugin("again", "1.0.0", HELLO, "\n");
    let manifest = repo.0.join("plugins/extra/again/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace("name = \"again\"", "name = \"hello\""),
    )
    .unwrap();
    fails("hello");
}

#[test]
fn 这个仓库的目录没有过期() {
    let (path, text) = generate(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let now = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    assert!(
        now == text,
        "plugins/index.json 过期了，请运行：cargo run -p kuaid -- plugin index ."
    );
}
