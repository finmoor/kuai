use super::*;
use crate::native::installed::Installed;
use fr_core::library::ListAsk;
use fr_core::plugins::{Pack, State};

mod finds;
mod shots;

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

/// 一个插件源的仓库。
struct Hub(PathBuf);

impl Hub {
    fn new(dir: PathBuf) -> Hub {
        Hub::with(dir, false, true)
    }

    /// `crlf`：照 Windows 上的 `core.autocrlf`，工作区里是 CRLF，存进去是 LF。`partial`：认不认 `--filter`。
    fn with(dir: PathBuf, crlf: bool, partial: bool) -> Hub {
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Hub(dir);
        hub.git(&["init", "--quiet", "--initial-branch=trunk"]);
        for (name, value) in [
            ("core.autocrlf", crlf.to_string()),
            ("core.safecrlf", "false".to_string()),
            ("uploadpack.allowFilter", partial.to_string()),
            ("user.name", "a".to_string()),
            ("user.email", "a@example.com".to_string()),
            ("commit.gpgSign", "false".to_string()),
        ] {
            hub.git(&["config", name, &value]);
        }
        hub
    }

    fn git(&self, args: &[&str]) -> String {
        self.feed(args, None)
    }

    fn feed(&self, args: &[&str], stdin: Option<&str>) -> String {
        let stdin = stdin.map(|text| text.as_bytes().to_vec());
        let bounds = Bounds {
            time: READ,
            output: OUT_MAX,
            stop: None,
        };
        let env = source::git_env("", "", &self.0);
        match fr_core::exec::unattended_with(&self.0, args, stdin, &env, bounds) {
            Ok(Ended::Done(out, done)) if done.code == Some(0) => line(out),
            Ok(Ended::Done(_, done)) => panic!("git {args:?}：{}", done.stderr),
            _ => panic!("git {args:?} 没做完"),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// 一个插件：`eol` 是工作区里的行尾。
    fn plugin(&self, name: &str, version: &str, more: &str, eol: &str) {
        let at = |file: &str| format!("{PLUGINS}/{name}/{file}");
        let text = |text: &str| text.replace('\n', eol);
        self.write(
            &at(installed::MANIFEST),
            &text(&manifest(name, version, more)),
        );
        self.write(&at("main.js"), &text(&format!("// {version}\n// 第二行\n")));
        self.write(&at("raw.bin"), "\0\r\n\0\n");
        self.write(&at(README), &text("用法\n\n第二段\n"));
        self.write(
            &at(CHANGES),
            &text(&format!("## {version} · 2026-12-22\n\n- 改动\n")),
        );
    }

    fn commit(&self) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--allow-empty", "-m", "x"]);
    }

    /// 只有 `hello` 这个版本的一次提交。
    fn release(&self, version: &str) {
        self.plugin("hello", version, HELLO, "\n");
        self.commit();
    }

    fn url(&self) -> String {
        source::shown(&self.0.to_string_lossy())
    }
}

const HELLO: &str = "[[command]]\nid = \"hello\"\nname = \"打招呼\"\nwhere = [\"session\"]\n";

fn manifest(name: &str, version: &str, more: &str) -> String {
    let head =
        format!("name = \"{name}\"\nversion = \"{version}\"\nrun = [\"node\", \"main.js\"]\n");
    let about = "about = \"打招呼\"\nabout_en = \"Says hello\"\n";
    format!("protocol = {}\n{head}{about}{more}", fr_plugin::PROTOCOL)
}

/// `home` 当 `~/.kuai`，官方的源在 `url`。
fn open(home: &Path, url: &str) -> Library {
    let library = Library::default();
    library.load_from(home, url, &|_| String::new());
    library
}

/// 一个插件源也没读过的主机，和装插件的地方。
fn installed(dir: &Path) -> Installed {
    let store = Installed::default();
    store.load(dir.join("installed"));
    store
}

fn add_as(library: &Library, url: &str, login: &str) -> Result<rules::Source, String> {
    let ask = rules::Add {
        url: url.into(),
        ..rules::Add::default()
    };
    library.add(&ask, login)
}

fn hold_as(library: &Library, url: &str, login: &str) -> Result<(), String> {
    let kept = Kept {
        url: url.into(),
        ..Kept::default()
    };
    library.hold(&kept, login)
}

/// 不算两个公开目录，有几个来源。
fn mine(library: &Library) -> usize {
    let all = library.all();
    all.iter().filter(|one| !one.kind.asks()).count()
}

fn names(listing: &Listing) -> Vec<&str> {
    let plugins = listing.plugins.iter();
    plugins.map(|one| one.item.name.as_str()).collect()
}

fn listed(library: &Library, query: &str, refresh: bool) -> Listing {
    let ask = ListAsk {
        query: query.to_string(),
        refresh,
        kept: false,
    };
    library.list(&ask).0
}

/// 官方那个源里 `name` 现在的版本，没旧不去读。
fn version(library: &Library, name: &str, refresh: bool) -> String {
    let all = listed(library, "", refresh);
    let found = all.pick("", name).unwrap();
    found.map_or(String::new(), |one| one.item.version.clone())
}

fn file(staged: &Staged, name: &str) -> String {
    std::fs::read_to_string(staged.dir().join(name)).unwrap()
}

/// 两边工作区里的行尾不一样，列出来的、装下来的都一样。
#[test]
fn 列出_介绍_装下来的都照存进去的_不管行尾() {
    let dir = scratch("eol");
    let windows = Hub::with(dir.0.join("windows"), true, true);
    let linux = Hub::with(dir.0.join("linux"), false, false);
    let mut trees = Vec::new();
    for (hub, eol) in [(&windows, "\r\n"), (&linux, "\n")] {
        hub.plugin("hello", "1.0.0", HELLO, eol);
        hub.plugin("other", "1.2.0", HELLO, eol);
        // 插件自己要的行尾：在各台机器上写出来不一样，装下来的不听它的
        hub.write(
            &format!("{PLUGINS}/other/.gitattributes"),
            &format!("*.js text eol=crlf{eol}"),
        );
        hub.commit();
        let library = open(
            &hub.0.join("../home").join(eol.len().to_string()),
            &hub.url(),
        );
        let all = listed(&library, "", false);
        assert_eq!(names(&all), ["hello", "other"]);
        let source = &all.sources[0];
        assert_eq!((source.count, source.error.as_str()), (2, ""));
        assert!(source.official && source.fetched > 0);
        assert_eq!(names(&listed(&library, "OTHER", false)), ["other"]);
        assert!(listed(&library, "没有的", false).plugins.is_empty());
        let other = &all.plugins[1];
        assert_eq!(other.item.version, "1.2.0");
        assert_eq!(other.item.updated, "2026-12-22");
        assert_eq!(other.item.path, "plugins/other");
        assert_eq!((other.blocked.as_str(), other.official), ("", true));
        trees.push(other.item.tree.clone());

        let intro = library.intro("", "other").unwrap().unwrap();
        assert_eq!(intro.readme, "用法\n\n第二段\n");
        assert_eq!(intro.changes[0].version, "1.2.0");
        assert_eq!(intro.changes[0].items, ["改动"]);
        assert_eq!(library.intro("", "nothing"), Ok(None));

        let shelf = library.holding("", "other").unwrap();
        let staged = (shelf.take(shelf.find("other").unwrap(), &dir.0)).unwrap();
        assert_eq!(file(&staged, "main.js"), "// 1.2.0\n// 第二行\n");
        assert_eq!(file(&staged, "raw.bin"), "\0\r\n\0\n");
    }
    assert!(!trees[0].is_empty() && trees[0] == trees[1]);
}

#[test]
fn 仓库又变了_装的还是读的时候那个提交() {
    for partial in [true, false] {
        let dir = scratch(&format!("moved-{partial}"));
        let hub = Hub::with(dir.0.join("hub"), false, partial);
        hub.release("1.0.0");
        let library = open(&dir.0.join("home"), &hub.url());
        let shelf = library.holding("", "hello").unwrap();

        hub.release("2.0.0");
        let intro = library.intro("", "hello").unwrap().unwrap();
        assert_eq!(intro.changes[0].version, "1.0.0");
        let staged = (shelf.take(shelf.find("hello").unwrap(), &dir.0)).unwrap();
        assert!(file(&staged, "main.js").starts_with("// 1.0.0"));
        // 没旧的不自己去读，要它读才读
        assert_eq!(version(&library, "hello", false), "1.0.0");
        assert_eq!(version(&library, "hello", true), "2.0.0");
        // 刚加进去的：手上的里面没有，再读一遍
        hub.plugin("fresh", "1.0.0", HELLO, "\n");
        hub.commit();
        assert!(library.holding("", "fresh").is_ok());
        let err = library.holding("", "nothing").err().unwrap();
        assert_eq!(err, "插件库中没有「nothing」");
    }
}

#[test]
fn 写得很大的_介绍只取开头_清单和更新记录不往盘上写() {
    let dir = scratch("big");
    let hub = Hub::new(dir.0.join("hub"));
    let at = |file: &str| format!("{PLUGINS}/hello/{file}");
    hub.plugin("hello", "1.0.0", HELLO, "\n");
    hub.write(&at(README), &"长".repeat(20 * TEXT_MAX / 3));
    hub.commit();
    let library = open(&dir.0.join("home"), &hub.url());
    let intro = library.intro("", "hello").unwrap().unwrap();
    assert!(intro.readme.starts_with("长长"));
    assert!(intro.readme.len() <= TEXT_MAX && intro.readme.ends_with("长长"));

    hub.write(&at(CHANGES), &"x".repeat(NOTES_MAX as usize + 1));
    hub.commit();
    let after = listed(&library, "", true);
    assert_eq!(names(&after), ["hello"], "接着用上次的");
    let why = &after.sources[0].error;
    assert!(why.contains("插件的清单和更新记录过大"), "{why}");
}

#[test]
fn 预览版看官方源的_next_分支_没有这个分支的看默认的() {
    let dir = scratch("next");
    let hub = Hub::new(dir.0.join("hub"));
    hub.release("1.0.0");
    assert_eq!((branch("3.1.0"), branch("3.1.0-preview.1")), ("", NEXT));
    let at = |home: &str, on: &'static str| {
        let library = Library::default();
        library.load_on(&dir.0.join(home), &hub.url(), on, &|_| String::new());
        version(&library, "hello", true)
    };
    assert_eq!(at("early", NEXT), "1.0.0", "还没有这个分支");
    // 下一版才能用的先放在那里：正式版看不到
    hub.git(&["checkout", "--quiet", "-b", NEXT]);
    hub.release("1.1.0");
    hub.git(&["checkout", "--quiet", "trunk"]);
    assert_eq!(at("early", NEXT), "1.1.0");
    assert_eq!(at("stable", ""), "1.0.0");
}

#[test]
fn 读不到的用上次的并说明_重启接着用_换了地方的不用() {
    let dir = scratch("offline");
    let home = dir.0.join("home");
    let hub = Hub::new(dir.0.join("hub"));
    let url = hub.url();
    let moved = dir.0.join("moved");
    let away = |gone: bool| {
        let (from, to) = [(&moved, &hub.0), (&hub.0, &moved)][usize::from(gone)];
        std::fs::rename(from, to).unwrap();
    };
    hub.release("1.0.0");
    away(true);
    // 一次都没读成过：里面有没有说不准
    let library = open(&home, &url);
    let none = listed(&library, "", false);
    let source = &none.sources[0];
    assert!(none.plugins.is_empty() && source.fetched == 0 && !source.error.is_empty());
    let err = library.intro("", "hello").unwrap_err();
    assert!(err.starts_with("无法读取来源「Kuai 官方」："), "{err}");
    assert_eq!(library.holding("", "hello").err().unwrap(), err);

    away(false);
    // 刚没读成，过一会儿才自己再读
    assert!(!listed(&library, "", false).sources[0].error.is_empty());
    let first = listed(&library, "", true);
    assert_eq!(
        (names(&first), first.sources[0].error.as_str()),
        (vec!["hello"], "")
    );

    away(true);
    let kept = listed(&library, "", true);
    assert_eq!(names(&kept), ["hello"]);
    assert_eq!(kept.sources[0].fetched, first.sources[0].fetched);
    assert!(!kept.sources[0].error.is_empty());
    let latest = library.latest(&url).unwrap();
    assert!(latest.is_err(), "没读成的不拿上次的充数");
    // 内容没旧，再打开时原因也还在
    let later = listed(&library, "", false);
    assert_eq!(later.sources[0].error, kept.sources[0].error);
    drop(library);

    // 重启：没旧就不去读；取到一半的、别的源留下的清掉
    let shelves = home.join("plugin-library");
    let mine = shelves.join(place(&url));
    std::fs::create_dir_all(mine.join("half/git")).unwrap();
    std::fs::create_dir_all(shelves.join("0123456789abcdef/1")).unwrap();
    let library = open(&home, &url);
    let again = listed(&library, "", false);
    assert_eq!(
        (names(&again), again.sources[0].error.as_str()),
        (vec!["hello"], "")
    );
    let count = |dir: &Path| std::fs::read_dir(dir).unwrap().count();
    assert_eq!((count(&shelves), count(&mine)), (1, 1));
    drop(library);
    let library = open(&home, &moved.to_string_lossy());
    let ask = ListAsk {
        kept: true,
        ..ListAsk::default()
    };
    let (elsewhere, _) = library.list(&ask);
    assert_eq!(
        (elsewhere.plugins.len(), elsewhere.sources[0].fetched),
        (0, 0)
    );
    assert_eq!(elsewhere.sources[0].error, "", "只要手上有的，不去读");
}

#[test]
fn 写得不对的不列_协议种类系统不合的写明() {
    let dir = scratch("blocked");
    let hub = Hub::new(dir.0.join("hub"));
    for name in ["fine", "renamed", "broken", "bare"] {
        hub.plugin(name, "1.0.0", HELLO, "\n");
    }
    let at = |name: &str| format!("{PLUGINS}/{name}/{}", installed::MANIFEST);
    hub.write(&at("renamed"), &manifest("fine", "1.0.0", HELLO));
    hub.write(&at("broken"), "name = ");
    std::fs::remove_file(hub.0.join(at("bare"))).unwrap();
    // 以后的清单，这一版读不全的也列得出来
    let protocol = |by: u32| format!("protocol = {by}\n");
    let ours = protocol(fr_plugin::PROTOCOL);
    let later = manifest("newer", "2.0.0", HELLO)
        .replace(&ours, &protocol(fr_plugin::PROTOCOL + 1))
        .replace(
            "run = [\"node\", \"main.js\"]",
            "run = { node = \"main.js\" }",
        );
    hub.write(&at("newer"), &later);
    let earlier = manifest("older", "0.1.0", HELLO);
    hub.write(&at("older"), &earlier.replace(&ours, &protocol(1)));
    let kind = format!("{HELLO}[[teleport]]\nid = \"x\"\n");
    hub.plugin("kind", "1.0.0", &kind, "\n");
    let others = ["windows", "linux", "macos"].iter();
    let others: Vec<String> = others
        .filter(|os| **os != Os::here().id())
        .map(|os| format!("{os:?}"))
        .collect();
    let elsewhere = format!("{HELLO}os = [{}]\n", others.join(", "));
    hub.plugin("elsewhere", "1.0.0", &elsewhere, "\n");
    hub.commit();
    // 工作区里不一定写得出来的：清单是链接的、目录名不能当插件名的、Windows 上不能当文件名的
    let blob = |text: &str| hub.feed(&["hash-object", "-w", "--stdin"], Some(text));
    let good = blob(&manifest("nul", "1.0.0", HELLO));
    for (mode, id, path) in [
        ("120000", blob("../fine/plugin.toml"), at("link")),
        ("100644", good.clone(), at("Bad Name")),
        ("100644", good.clone(), at("nul")),
        ("100644", good, "ab:c?/x".to_string()),
    ] {
        let info = format!("{mode},{id},{path}");
        hub.git(&[
            "-c",
            "core.protectNTFS=false",
            "update-index",
            "--add",
            "--cacheinfo",
            &info,
        ]);
    }
    hub.git(&[
        "-c",
        "core.protectNTFS=false",
        "commit",
        "--quiet",
        "-m",
        "x",
    ]);

    let library = open(&dir.0.join("home"), &hub.url());
    let all = listed(&library, "", false);
    assert_eq!(all.sources[0].error, "");
    let expected = ["elsewhere", "fine", "kind", "newer", "nul", "older"];
    assert_eq!(names(&all), expected);
    let store = installed(&dir.0);
    for one in &all.plugins {
        let name = one.item.name.as_str();
        assert_eq!(one.item.about(), "打招呼");
        let why = match name {
            "newer" | "kind" => "需要新版 Kuai",
            "older" => "不支持此版本的 Kuai",
            "elsewhere" => "仅支持",
            _ => "",
        };
        assert!(one.blocked.starts_with(why), "{name}：{}", one.blocked);
        assert_eq!(one.blocked.is_empty(), why.is_empty(), "{name}");
        // Windows 上装不成叫 nul 的，那是它自己的事
        if name == "nul" {
            continue;
        }
        let shelf = library.holding("", name).unwrap();
        let done = store.add_shelved(name, &shelf, &|_| false);
        match why {
            "" => assert_eq!(done, Ok(())),
            _ => assert_eq!(done, Err(one.blocked.clone())),
        }
        assert_eq!(store.one(name).is_some(), why.is_empty());
    }
}

#[test]
fn 装的_有没有新版比那个目录_不比仓库的提交() {
    let dir = scratch("update");
    let hub = Hub::new(dir.0.join("hub"));
    hub.plugin("other", "1.0.0", HELLO, "\n");
    hub.release("1.0.0");
    let library = open(&dir.0.join("home"), &hub.url());
    let store = installed(&dir.0);
    let add = || {
        let shelf = library.holding("", "hello").unwrap();
        store.add_shelved("hello", &shelf, &|_| false)
    };
    add().unwrap();
    let found = store.one("hello").unwrap();
    assert!(found.store && found.state == State::Unconfirmed);
    assert!(add().unwrap_err().contains("kuai plugin update hello"));

    let latest = |url: &str| library.latest(url);
    let newer = || {
        store.check_updates(&|_| String::new(), &latest);
        store.one("hello").unwrap().newer
    };
    // 仓库里别的地方变了
    hub.write("别处.txt", "x");
    hub.plugin("other", "1.1.0", HELLO, "\n");
    hub.commit();
    assert_eq!(newer(), None);
    // 内容变了、版本没变
    hub.write("plugins/hello/more.txt", "x");
    hub.commit();
    assert_eq!(newer().as_deref(), Some(""));

    hub.release("1.1.0");
    // 读回来了就看得到，不用另外检查；装着的是新的了就不提
    let shelf = || latest(&hub.url()).unwrap().unwrap();
    store.check_shelf(&shelf());
    assert_eq!(store.one("hello").unwrap().newer.as_deref(), Some("1.1.0"));
    assert_eq!(newer().as_deref(), Some("1.1.0"));
    let staged = store.fetch_again("hello", "", &latest).unwrap();
    store.swap("hello", staged, None).unwrap();
    store.check_shelf(&shelf());
    assert_eq!(store.one("hello").unwrap().newer, None);
    assert_eq!(newer(), None);
    let main = std::fs::read_to_string(store.one("hello").unwrap().dir.join("main.js")).unwrap();
    assert!(main.starts_with("// 1.1.0"), "{main}");

    // 从仓库里去掉了：不提，更新时写明
    tree::remove(&hub.0.join("plugins/hello"));
    hub.commit();
    assert_eq!(newer(), None);
    let gone = store.fetch_again("hello", "", &latest).err().unwrap();
    assert_eq!(gone, "插件库中没有「hello」");
}

/// 检查更新要一会儿：中途又读过一遍、插件更新好了，拿着旧的看出来的不算。
#[test]
fn 复制来的_内容和来源里的一样才算是那里的() {
    let dir = scratch("copied");
    let hub = Hub::new(dir.0.join("hub"));
    hub.release("1.0.0");
    let library = open(&dir.0.join("home"), &hub.url());
    let shelf = library.at(&hub.url()).unwrap().read(false).0.unwrap();
    let there = installed(&dir.0.join("there"));
    there.add_shelved("hello", &shelf, &|_| false).unwrap();
    let (pack, bytes) = there.export("hello").unwrap();
    let pack = Pack {
        from: "dev".into(),
        source: "https://example.com/hub".into(),
        path: "plugins/hello".into(),
        tree: shelf.find("hello").unwrap().tree.clone(),
        ..pack
    };
    // `read`：这台主机读过那个源没有
    let copy = |to: &str, bytes: &[u8], read: bool| {
        let store = installed(&dir.0.join(to));
        let has = |_: &str, name: &str, tree: &str| read && library.has(&hub.url(), name, tree);
        store.import(&pack, bytes, &|_| false, &has).unwrap();
        store
    };
    let proven = |store: &Installed| store.one("hello").unwrap().proven;
    assert!(proven(&copy("same", &bytes, true)));
    // 改过内容，还说是那一份
    let mut other = bytes.clone();
    let main = b"// 1.0.0";
    let at = other.windows(main.len()).position(|one| one == main);
    other[at.unwrap()] = b'#';
    let changed = copy("changed", &other, true);
    assert!(!proven(&changed));
    // 复制来的时候还没读过那个源：读到了再核对
    let late = copy("late", &bytes, false);
    assert!(!proven(&late));
    let read = Shelf {
        dir: shelf.dir.clone(),
        note: Note {
            url: pack.source.clone(),
            ..shelf.note.clone()
        },
        login: shelf.login.clone(),
        old: AtomicBool::new(false),
    };
    late.check_shelf(&read);
    assert!(proven(&late));
    assert_eq!(late.one("hello").unwrap().newer, None);
    changed.check_shelf(&read);
    assert!(!proven(&changed));
    assert_eq!(changed.one("hello").unwrap().newer, Some(String::new()));
}

#[test]
fn 检查更新时读过更新的_插件更新好了_旧的结果不算() {
    let dir = scratch("late");
    let hub = Hub::new(dir.0.join("hub"));
    let library = open(&dir.0.join("home"), &hub.url());
    let shelf = |version: &str| {
        hub.release(version);
        library.latest(&hub.url()).unwrap().unwrap()
    };
    let store = installed(&dir.0);
    let old = shelf("1.0.0");
    store.add_shelved("hello", &old, &|_| false).unwrap();
    let new = shelf("1.1.0");
    assert!(old.fetched() < new.fetched());

    let newer = || store.one("hello").unwrap().newer;
    let meanwhile = |_: &str| {
        store.check_shelf(&new);
        Some(Ok(old.clone()))
    };
    store.check_updates(&|_| String::new(), &meanwhile);
    assert_eq!(newer().as_deref(), Some("1.1.0"));
    store.check_shelf(&old);
    assert_eq!(newer().as_deref(), Some("1.1.0"));

    let updated = |_: &str| {
        let staged = store.fetch_again("hello", "", &|_| Some(Ok(new.clone())));
        store.swap("hello", staged.unwrap(), None).unwrap();
        Some(Ok(new.clone()))
    };
    store.check_updates(&|_| String::new(), &updated);
    assert_eq!(newer(), None);
}

/// 要求重读时别人正读着、是早就开始的：它读到的可能是变之前的，等它完了自己再读。
#[test]
fn 要求重读_等到的是早就开始的_再读一遍() {
    let dir = scratch("again");
    let hub = Hub::new(dir.0.join("hub"));
    hub.release("1.0.0");
    let library = open(&dir.0.join("home"), &hub.url());
    let one = library.all().remove(0);
    let before = Instant::now();
    one.read(true);
    // 记的是什么时候开始读的
    let (started, _) = one.last.locked().clone().unwrap();
    assert!(started - before < before.elapsed() / 2);

    let reading = one.reading.locked();
    hub.release("1.1.0");
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| one.read(true).0.unwrap());
        std::thread::sleep(Duration::from_millis(100));
        drop(reading);
        let shelf = asked.join().unwrap();
        assert_eq!(shelf.find("hello").unwrap().version, "1.1.0");
    });
}

/// 官方的（只有 hello）、甲（hello、solo、only）、乙（hello、solo）。
struct Three {
    dir: Scratch,
    official: Hub,
    one: Hub,
    two: Hub,
}

impl Three {
    fn new(name: &str) -> Three {
        let dir = scratch(name);
        let hub = |name: &str, plugins: &[(&str, &str)]| {
            let hub = Hub::new(dir.0.join(name));
            for (plugin, version) in plugins {
                hub.plugin(plugin, version, HELLO, "\n");
            }
            hub.commit();
            hub
        };
        Three {
            official: hub("official", &[("hello", "1.0.0")]),
            one: hub(
                "one",
                &[("hello", "2.0.0"), ("solo", "2.0.0"), ("only", "2.0.0")],
            ),
            two: hub("two", &[("hello", "3.0.0"), ("solo", "3.0.0")]),
            dir,
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.0.join("home")
    }

    fn library(&self) -> Library {
        open(&self.home(), &self.official.url())
    }

    /// 存着几个源取来的。
    fn shelves(&self) -> usize {
        std::fs::read_dir(self.home().join("plugin-library")).map_or(0, |dir| dir.count())
    }
}

#[test]
fn 添加插件源_读得到插件才加_重启以后还在() {
    let three = Three::new("add");
    let library = three.library();
    let added = add_as(&library, &three.one.url(), "").unwrap();
    assert_eq!((added.plugins, added.builtin), (3, false));
    assert_eq!(added.url, three.one.url());
    let all = listed(&library, "", false);
    assert_eq!(names(&all), ["hello", "hello", "only", "solo"]);
    assert_eq!(
        all.plugins
            .iter()
            .map(|one| one.official)
            .collect::<Vec<_>>(),
        [true, false, false, false]
    );
    assert_eq!(three.shelves(), 2);

    let empty = Hub::new(three.dir.0.join("empty"));
    let other = Hub::new(three.dir.0.join("other"));
    other.write("src/plugin.toml", "x");
    other.commit();
    let plain = three.dir.0.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let nothing = "未找到技能、MCP 服务或插件";
    for (url, why) in [
        // 写法不一样，是同一个
        (format!("{}/", three.one.url()), "已添加过该来源"),
        (three.official.url(), "已添加过该来源"),
        (empty.url(), nothing),
        (other.url(), nothing),
        (text(&three.dir.0.join("none")), "找不到目录"),
        ("  ".to_string(), "未指定地址"),
        (text(&plain), ""),
    ] {
        let err = add_as(&library, &url, "").unwrap_err();
        assert!(err.starts_with(why) && !err.is_empty(), "{url}：{err}");
    }
    assert_eq!(
        (mine(&library), three.shelves()),
        (2, 2),
        "没加成的不留下东西"
    );
    drop(library);

    // 重启以后不用再读
    tree::remove(&three.one.0);
    let library = three.library();
    let all = listed(&library, "", false);
    assert_eq!(names(&all), ["hello", "hello", "only", "solo"]);
    assert_eq!(all.sources[1].error, "");
    // 一个读不到不挡别的
    three.official.release("1.1.0");
    let all = listed(&library, "", true);
    assert_eq!(all.plugins[0].item.version, "1.1.0");
    assert_eq!(all.sources[0].error, "");
    assert!(!all.sources[1].error.is_empty() && all.sources[1].count == 3);
}

#[test]
fn 官方的一次都没读成_同名插件要指定了源才装别处的() {
    let three = Three::new("unread");
    let away = three.dir.0.join("away");
    std::fs::rename(&three.official.0, &away).unwrap();
    let library = three.library();
    let one = three.one.url();
    add_as(&library, &one, "").unwrap();
    let from = |source: &str, name: &str| {
        let shelf = library.holding(source, name);
        shelf.map(|shelf| shelf.find(name).unwrap().version.clone())
    };
    let err = from("", "hello").unwrap_err();
    assert!(err.starts_with("无法读取来源「Kuai 官方」："), "{err}");
    assert!(err.ends_with(&format!("请指定该来源：{one}")), "{err}");
    assert_eq!(from(&one, "hello").as_deref(), Ok("2.0.0"));

    std::fs::rename(&away, &three.official.0).unwrap();
    assert_eq!(from("", "hello").as_deref(), Ok("1.0.0"));
    assert_eq!(from("", "only").as_deref(), Ok("2.0.0"));
}

#[test]
fn 同名的_没说哪个源先装官方的_各看各的源有没有新版() {
    let three = Three::new("same");
    let library = three.library();
    for hub in [&three.one, &three.two] {
        add_as(&library, &hub.url(), "").unwrap();
    }
    let (one, two) = (three.one.url(), three.two.url());
    let from = |source: &str, name: &str| {
        let shelf = library.holding(source, name);
        shelf.map(|shelf| shelf.find(name).unwrap().version.clone())
    };
    assert_eq!(from("", "hello").as_deref(), Ok("1.0.0"));
    assert_eq!(from(&one, "hello").as_deref(), Ok("2.0.0"));
    assert_eq!(from("", "only").as_deref(), Ok("2.0.0"));
    let both = format!("多个来源中有「solo」，请指定来源：{one}、{two}");
    assert_eq!(from("", "solo"), Err(both));
    assert_eq!(from(&two, "solo").as_deref(), Ok("3.0.0"));
    assert_eq!(from(&two, "only"), Err("插件库中没有「only」".to_string()));
    let absent = from("https://github.com/a/b", "hello");
    assert_eq!(absent, Err("未添加来源「a/b」".to_string()));
    let read = |source: &str| library.intro(source, "hello").unwrap().unwrap();
    assert_eq!(read(&two).changes[0].version, "3.0.0");
    assert_eq!(read("").changes[0].version, "1.0.0");

    // 装的是甲的：官方的、乙的变了与它无关
    let store = installed(&three.dir.0);
    let shelf = library.holding(&one, "hello").unwrap();
    store.add_shelved("hello", &shelf, &|_| false).unwrap();
    drop(shelf);
    let ask = ListAsk::default();
    let look = || {
        let (listing, shelves) = library.list(&ask);
        shelves.iter().for_each(|shelf| store.check_shelf(shelf));
        let at = |one: &&Listed| store.one("hello").unwrap().source == one.source;
        (listing
            .plugins
            .iter()
            .find(at)
            .unwrap()
            .item
            .version
            .clone())
            + store.one("hello").unwrap().newer.as_deref().unwrap_or("-")
    };
    assert_eq!(look(), "2.0.0-");
    let latest = |url: &str| library.latest(url);
    let check = || {
        store.check_updates(&|_| String::new(), &latest);
        store.one("hello").unwrap().newer
    };
    three.official.release("9.0.0");
    three.two.release("9.0.0");
    assert_eq!(check(), None);
    three.one.release("2.1.0");
    assert_eq!(check().as_deref(), Some("2.1.0"));
    assert_eq!(look(), "2.1.02.1.0");
    assert_eq!(store.shelves(), [library::key(&one)].into());

    // 移除了甲：装着的照样用，不再说有新版，更新时写明
    assert_eq!(library.remove(&format!("{one}/")), Ok(()));
    assert_eq!(listed(&library, "", false).sources.len(), 2);
    assert_eq!(three.shelves(), 2);
    assert_eq!(check(), None);
    assert!(!store.one("hello").unwrap().unchecked);
    let err = store.fetch_again("hello", "", &latest).err().unwrap();
    assert_eq!(err, format!("未添加来源「{one}」"));
    assert_eq!(library.remove(&one), Err(err));
    let kept = library.remove(&three.official.url());
    assert_eq!(kept, Err("内置的来源无法移除".to_string()));
    drop(library);
    assert_eq!(mine(&three.library()), 2);
}

#[test]
fn 地址里的登录_读的时候带着_加过的能换() {
    let dir = scratch("login");
    let (url, asked) = source::tests::server();
    let library = Library::default();
    // 重启以后从密钥库里拿出来的
    library.load_from(&dir.0.join("home"), &url, &|asked| match asked == url {
        true => "me:old".to_string(),
        false => String::new(),
    });
    let sent = |login: &str| {
        let header = asked.recv_timeout(Duration::from_secs(30)).unwrap();
        while asked.try_recv().is_ok() {}
        let expected = fr_core::b64::encode(login.as_bytes());
        assert_eq!(header, format!("Basic {expected}"));
    };
    let all = listed(&library, "", true);
    assert!(all.sources[0].error.contains("未找到仓库"), "{all:?}");
    sent("me:old");
    let other = url.replace("/a/b.git", "/c/d.git");
    let err = add_as(&library, &other, "me:to%40ken").unwrap_err();
    assert!(!err.contains("ken"), "{err}");
    sent("me:to@ken");
    assert_eq!(mine(&library), 1);
}

/// 不带登录存着：地址里带的由调用的人拆出来另存。
#[test]
fn 照别的主机的加_不去读_换了写法的只留一个() {
    let dir = scratch("hold");
    let home = dir.0.join("home");
    let official = "https://example.com/official";
    let library = open(&home, official);
    let urls = |library: &Library| -> Vec<String> {
        (library.added().unwrap().into_iter())
            .map(|one| one.url)
            .collect()
    };
    hold_as(&library, "https://example.com/a/b.git", "").unwrap();
    hold_as(&library, "https://example.com/a/b", "me:pw").unwrap();
    assert_eq!(urls(&library), ["https://example.com/a/b"]);
    assert!(hold_as(&library, "https://example.com/official.git", "").is_err());
    assert_eq!(library.official_url(), official);
    assert_eq!(urls(&open(&home, official)), ["https://example.com/a/b"]);
    library.remove("https://example.com/a/b.git").unwrap();
    assert!(urls(&library).is_empty());
}

#[test]
fn 记下的只有地址() {
    let three = Three::new("file");
    let library = three.library();
    add_as(&library, &three.one.url(), "").unwrap();
    let text = std::fs::read_to_string(three.home().join(FILE)).unwrap();
    let file: File = serde_json::from_str(&text).unwrap();
    assert_eq!(file.sources[0].url, three.one.url());
    assert!(file.sources[0].added > 0);
    // 官方的写在里面的不当两个
    let again = open(&three.home(), &three.one.url());
    let all = again.all();
    assert_eq!((mine(&again), all[0].official), (1, true));
}
