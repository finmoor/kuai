use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use std::time::Instant;

use serde_json::json;

use super::*;

/// 别的主机报的项目。
type Others = Arc<Mutex<Vec<(String, Spot)>>>;

/// 连得上的别的主机，和各自报的。
type Links = Arc<Mutex<BTreeMap<String, std::sync::Weak<Memory>>>>;

struct Bench {
    memory: Arc<Memory>,
    home: PathBuf,
    others: Others,
    links: Links,
    /// 说给插件听的：做了什么、是哪几条
    told: Arc<Mutex<Vec<String>>>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Bench {
    fn new() -> Bench {
        Bench::with(super::tidy::tests::Fake::default())
    }

    fn with(talks: super::tidy::tests::Fake) -> Bench {
        Bench::on("m1", talks)
    }

    /// 主机 `machine` 上的。
    fn on(machine: &str, talks: super::tidy::tests::Fake) -> Bench {
        static NTH: AtomicUsize = AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("kuai-memory-{}-{nth}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("app/.git")).unwrap();
        let (repo, config) = (home.join("app"), home.join("claude"));
        let (others, links) = (Others::default(), Links::default());
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let cell: Arc<OnceLock<std::sync::Weak<Memory>>> = Arc::default();
        let memory = |cell: &Arc<OnceLock<std::sync::Weak<Memory>>>| cell.get()?.upgrade();
        let around = crate::projects::Around {
            machine: machine.into(),
            repos: Box::new({
                let home = home.clone();
                move || {
                    let more = std::fs::read_dir(home.join("more")).into_iter().flatten();
                    (more.flatten().map(|dir| dir.path()))
                        .chain([repo.clone()])
                        .map(|dir| dir.to_string_lossy().into_owned())
                        .collect()
                }
            }),
            others: Box::new({
                let others = others.clone();
                move || others.locked().clone()
            }),
            used: Box::new({
                let cell = cell.clone();
                move |id| memory(&cell).is_some_and(|memory| memory.uses(id))
            }),
            moved: Box::new({
                let cell = cell.clone();
                move |from, to, machine| {
                    if let Some(memory) = memory(&cell) {
                        memory.moved(from, to, machine);
                    }
                }
            }),
            changed: Box::new(|| {}),
        };
        let around = Around {
            projects: Arc::new(Projects::load(&home.join(".kuai"), around)),
            called: Box::new(|machine| Some(format!("host-{machine}"))),
            hosts: Box::new({
                let (others, links, me) = (others.clone(), links.clone(), machine.to_string());
                move || {
                    let links = links.locked();
                    let known: BTreeSet<String> = (others.locked().iter())
                        .map(|(machine, _)| machine.clone())
                        .collect();
                    (std::iter::once(me.clone()).chain(known))
                        .map(|machine| {
                            let far = links.get(&machine).and_then(|one| one.upgrade());
                            let host = api::Host {
                                name: format!("host-{machine}"),
                                live: machine == me || far.is_some(),
                                own: 0,
                                machine,
                                can: None,
                            };
                            (host, far.map(|far| far.report()).unwrap_or_default())
                        })
                        .collect()
                }
            }),
            far: Box::new({
                let links = links.clone();
                move |machine, method, params| {
                    let far = links.locked().get(machine).and_then(|one| one.upgrade());
                    far.unwrap().request(method, params, None)
                }
            }),
            claude: Box::new(move || vec![config.clone(), config.join("..").join("claude")]),
            changed: Box::new(|| {}),
            happened: Box::new({
                let told = told.clone();
                move |one| (told.locked()).push(format!("{} {}", one.did, one.notes.join(",")))
            }),
            talks: Box::new(talks),
            seats: Box::new(Vec::new),
        };
        let memory = Arc::new(Memory::load(&home.join(".kuai"), around));
        let _ = cell.set(Arc::downgrade(&memory));
        Bench {
            memory,
            home,
            others,
            links,
            told,
        }
    }

    /// 连得上 `to`，也听说了它上面有什么。
    fn reaches(&self, to: &Bench) {
        self.hears(to);
        let machine = to.memory.machine().to_string();
        let weak = Arc::downgrade(&to.memory);
        self.links.locked().insert(machine, weak);
    }

    /// 到现在为止说给插件听的。
    fn heard(&self) -> Vec<String> {
        std::mem::take(&mut self.told.locked())
    }

    /// 在主机 `on` 上看。
    fn shelf_on(&self, on: &str) -> Shelf {
        serde_json::from_value(self.ask(method::LIST, json!({ "on": on })).unwrap()).unwrap()
    }

    /// `app` 的远端。
    fn remote(&self, url: &str) {
        let config = format!("[remote \"origin\"]\n\turl = {url}\n");
        let path = self.home.join("app/.git/config");
        std::fs::write(&path, config).unwrap();
        // 改动的时间要和上次的不一样
        static LATER: AtomicUsize = AtomicUsize::new(1);
        let later = Duration::from_secs(LATER.fetch_add(1, Ordering::Relaxed) as u64);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() + later)
            .unwrap();
    }

    /// 听说另一台上有哪些项目。
    fn hears(&self, from: &Bench) {
        let projects = &from.memory.around.projects;
        let machine = projects.machine().to_string();
        let mut others = self.others.locked();
        others.retain(|(one, _)| *one != machine);
        others.extend(
            projects
                .told()
                .into_iter()
                .map(|spot| (machine.clone(), spot)),
        );
    }

    fn save(&self, name: &str, text: &str) {
        let rev = self.item(name).map(|item| item.rev).unwrap_or_default();
        let args = json!({
            "name": name, "description": format!("About {name}"), "type": "project", "text": text, "rev": rev
        });
        let told = self.tool("memory_save", args);
        assert!(!told.error, "{}", told.text);
    }

    /// 账上的几条都收下，按那台报的删掉没有的。
    fn takes(&self, from: &Bench) {
        use crate::replica::homes::Swap;
        use fr_core::ledger::{Fields, Step};
        let read = |bench: &Bench| -> BTreeMap<String, Fields> {
            let home = bench.memory.read_sync().unwrap();
            (home.items.into_iter())
                .map(|item| (item.key, item.fields))
                .collect()
        };
        let (mine, theirs) = (read(self), read(from));
        let keys: BTreeSet<&String> = mine.keys().chain(theirs.keys()).collect();
        for key in keys {
            let step = Step {
                key: key.clone(),
                from: mine.get(key).cloned(),
                to: theirs.get(key).cloned(),
                into: None,
            };
            if step.from == step.to {
                continue;
            }
            let swap = Swap {
                step: &step,
                secrets: &BTreeMap::new(),
                folded: &|_| None,
            };
            // 和账上的一样：不一样的会报「更新后仍与其他主机不同」
            let now = self.memory.put_sync(&swap).ok();
            assert_eq!(now, Some(step.to.clone()), "{key}");
        }
    }

    fn app(&self) -> String {
        self.home.join("app").to_string_lossy().into_owned()
    }

    fn ask(&self, method: &str, params: Value) -> Result<Value> {
        self.memory.request(method, params, None)
    }

    fn open(&self, take: &str) -> Place {
        self.ask(method::SWITCH, json!({ "on": true, "take": take }))
            .unwrap();
        self.shelf().projects.pop().unwrap()
    }

    fn shelf(&self) -> Shelf {
        serde_json::from_value(self.ask(method::LIST, json!({})).unwrap()).unwrap()
    }

    fn book(&self) -> Book {
        let ask = json!({ "dir": self.app() });
        serde_json::from_value(self.ask(method::BOOK, ask).unwrap()).unwrap()
    }

    fn item(&self, name: &str) -> Option<Item> {
        self.book().items.into_iter().find(|item| item.name == name)
    }

    fn tool(&self, name: &str, args: Value) -> Told {
        self.memory.tool("codex", &self.app(), name, &args)
    }

    /// Claude Code 自己原来的目录。
    fn own(&self) -> PathBuf {
        let one = self.memory.find("", &self.app()).unwrap();
        let name = fr_core::claude_code::project_dir(&one.dir);
        let dir = self.home.join("claude/projects").join(name).join("memory");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Kuai 给 Claude Code 的那份。
    fn theirs(&self) -> PathBuf {
        self.memory.for_claude(&self.app()).unwrap()
    }

    fn align(&self) {
        let one = self.memory.on(&self.app()).unwrap();
        self.memory.align(&one, true).unwrap();
    }
}

fn file(about: &str, kind: &str, text: &str) -> String {
    format!("---\nname: x\ndescription: {about}\nmetadata:\n  type: {kind}\n---\n\n{text}\n")
}

#[test]
fn 开着才有_别家用工具读写_带着版本改() {
    let bench = Bench::new();
    assert!(
        !bench.memory.carries(&bench.app(), "codex") && bench.tool("memory_index", json!({})).error
    );
    let place = bench.open("none");
    assert!(place.on && place.seats.len() == 1 && bench.memory.any());

    let save = |rev: &str, text: &str| {
        let args = json!({
            "name": "build", "description": "Build with make", "type": "project", "text": text, "rev": rev
        });
        bench.tool("memory_save", args)
    };
    assert!(!save("", "Run make.").error);
    let item = bench.item("build").unwrap();
    assert_eq!(
        (item.by.as_str(), item.kind, item.out),
        ("codex", Kind::Project, false)
    );
    let index = bench.tool("memory_index", json!({})).text;
    assert!(index.contains("- build — ") && index.contains("memory_save"));
    assert!(
        bench
            .tool("memory_read", json!({ "name": "build" }))
            .text
            .contains(&item.rev)
    );
    // 没带版本、版本旧了的：回现在的内容
    let stale = save("", "Run ninja.");
    assert!(stale.error && stale.text.contains("Run make.") && stale.text.contains(&item.rev));
    assert!(!save(&item.rev, "Run ninja.").error);
    // 用户的要求要有原话
    let args =
        json!({ "name": "tone", "description": "Short", "type": "feedback", "text": "Be brief" });
    assert!(bench.tool("memory_save", args.clone()).error);
    let mut quoted = args;
    quoted["quote"] = json!("keep it short");
    assert!(!bench.tool("memory_save", quoted).error);
    assert_eq!(bench.item("tone").unwrap().quote, "keep it short");
    // 密钥不收
    let secret = json!({
        "name": "key", "description": "d", "type": "project", "text": "ghp_0123456789abcdefghij0123456789abcdef"
    });
    assert!(
        bench
            .tool("memory_save", secret)
            .text
            .contains("credential")
    );
    // 归档了还搜得到，不在索引里
    let rev = bench.item("build").unwrap().rev;
    assert!(
        bench
            .tool("memory_archive", json!({ "name": "build", "rev": "x" }))
            .error
    );
    assert!(
        !bench
            .tool("memory_archive", json!({ "name": "build", "rev": rev }))
            .error
    );
    assert!(
        bench
            .tool("memory_search", json!({ "query": "ninja" }))
            .text
            .contains("(archived)")
    );
    assert!(
        !bench
            .tool("memory_index", json!({}))
            .text
            .contains("build.md")
    );

    // 关了：工具不能用，内容还在，再开接着用
    bench.ask(method::SWITCH, json!({ "on": false })).unwrap();
    assert!(bench.tool("memory_index", json!({})).error && !bench.memory.any());
    assert_eq!(bench.open("none").count, 1);
}

#[test]
fn 界面上改_会话里的_ai_不能开关和删() {
    let bench = Bench::new();
    let key = bench.open("none").key;
    let save = |params: Value| {
        let note = bench.ask(method::SAVE, params)?;
        anyhow::Ok(serde_json::from_value::<Note>(note).unwrap())
    };
    let note =
        save(json!({ "key": key, "about": "发版前先跑测试", "kind": "feedback", "text": "先跑" }));
    let note = note.unwrap();
    assert!(note.name.starts_with("note-") && note.by == "you");
    let rev = note.rev();
    let edit = json!({ "key": key, "name": note.name, "rev": rev, "about": "A", "kind": "project", "text": "b" });
    save(edit.clone()).unwrap();
    assert!(save(edit).is_err(), "已经改过了");
    let change = |act: &str, by: Option<&str>| {
        let ask = json!({ "key": key, "names": [note.name], "act": act });
        bench.memory.request(method::CHANGE, ask, by)
    };
    change("pin", None).unwrap();
    assert!(bench.item(&note.name).unwrap().pinned);
    change("archive", Some("claude")).unwrap();
    let item = bench.item(&note.name).unwrap();
    assert!(item.archived && !item.pinned);
    assert!(change("remove", Some("claude")).is_err());
    let off = json!({ "on": false });
    assert!(
        bench
            .memory
            .request(method::SWITCH, off, Some("claude"))
            .is_err()
    );
    change("remove", None).unwrap();
    assert!(bench.item(&note.name).is_none() && change("remove", None).is_err());
}

#[test]
fn 导入_原件不动_以后新增的再补() {
    let bench = Bench::new();
    let own = bench.own();
    std::fs::write(own.join("MEMORY.md"), "- [a](a.md)\n").unwrap();
    std::fs::write(own.join("a.md"), file("About a", "feedback", "Text a")).unwrap();
    std::fs::write(
        own.join("Big_Note.md"),
        file(&"long ".repeat(60), "project", "Text b"),
    )
    .unwrap();
    std::fs::write(own.join("key.md"), "password = abcdef123456789").unwrap();
    let place = bench.open("copy");
    assert_eq!(
        (place.count, place.own, place.fresh),
        (2, 3, 1),
        "像密钥的没导"
    );
    let big = bench.item("big-note").unwrap();
    assert!(big.about.chars().count() <= ABOUT_MOST && big.by == "claude");
    let ask = json!({ "key": place.key, "name": "big-note" });
    let note: Note = serde_json::from_value(bench.ask(method::READ, ask).unwrap()).unwrap();
    assert!(note.text.contains("Text b") && note.text.starts_with("long long"));
    assert!(
        std::fs::read_to_string(own.join("a.md"))
            .unwrap()
            .contains("Text a")
    );

    // 原件改了、又多了一个；这边没改过的照着更新，改过的另存
    std::fs::write(own.join("a.md"), file("About a", "feedback", "Text a2")).unwrap();
    std::fs::write(own.join("c.md"), file("About c", "project", "Text c")).unwrap();
    let import = || {
        bench
            .ask(method::IMPORT, json!({ "dir": bench.app() }))
            .unwrap()
    };
    import();
    assert_eq!(bench.book().items.len(), 3);
    let edit = json!({
        "key": place.key, "name": "a", "rev": bench.item("a").unwrap().rev, "about": "mine", "kind": "project",
        "text": "mine"
    });
    bench.ask(method::SAVE, edit).unwrap();
    std::fs::write(own.join("a.md"), file("About a", "feedback", "Text a3")).unwrap();
    import();
    assert!(bench.item("a").unwrap().about == "mine" && bench.item("a-2").unwrap().clash);

    // 关了再开：关着的时候新写的还看得出来
    bench.ask(method::SWITCH, json!({ "on": false })).unwrap();
    std::fs::write(own.join("d.md"), file("About d", "project", "Text d")).unwrap();
    let place = bench.open("none");
    assert_eq!((place.on, place.fresh), (true, 2));
}

#[test]
fn 和_claude_code_那份对齐() {
    let bench = Bench::new();
    bench.open("none");
    let save = |name: &str, text: &str| {
        let rev = bench.item(name).map(|item| item.rev).unwrap_or_default();
        let args = json!({
            "name": name, "description": format!("About {name}"), "type": "project", "text": text, "rev": rev
        });
        let told = bench.tool("memory_save", args);
        assert!(!told.error, "{}", told.text);
    };
    save("one", "First");
    let dir = bench.theirs();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    assert!(read("one.md").contains("First") && read("MEMORY.md").contains("- one.md — "));

    // 它写的收进来，文件名换算过的跟着改名；索引里多写的一行也收
    std::fs::write(
        dir.join("Two_X.md"),
        file("About two", "feedback", "Second"),
    )
    .unwrap();
    std::fs::write(
        dir.join("MEMORY.md"),
        read("MEMORY.md") + "- Tests need Node 22\n",
    )
    .unwrap();
    bench.align();
    let two = bench.item("two-x").unwrap();
    assert!(two.by == "claude" && two.kind == Kind::Feedback);
    assert!(!dir.join("Two_X.md").exists() && read("two-x.md").contains("Second"));
    assert!(
        bench
            .book()
            .items
            .iter()
            .any(|item| item.about == "Tests need Node 22")
    );
    let heard = bench.heard();
    assert!(heard[0] == "save one" && heard[1].starts_with("save two-x,note-") && heard.len() == 2);
    let count = bench.book().items.len();
    bench.align();
    assert_eq!(bench.book().items.len(), count, "再对齐一次不多不少");
    assert!(bench.heard().is_empty());

    // 这边改了，它那份跟着改；它改了，正本跟着改，它的文件不重写
    save("one", "First, changed");
    assert!(read("one.md").contains("First, changed"));
    let text = file("About one", "project", "By Claude");
    std::fs::write(dir.join("one.md"), &text).unwrap();
    bench.align();
    assert!(read("one.md") == text);
    assert!(
        bench
            .tool("memory_read", json!({ "name": "one" }))
            .text
            .contains("By Claude")
    );

    // 都改了：正本留着，它的另存
    std::fs::write(dir.join("one.md"), file("About one", "project", "Theirs")).unwrap();
    let one = bench.memory.on(&bench.app()).unwrap();
    let mut mine = bench.memory.whole(&one).get("one").unwrap().clone();
    mine.text = "Mine".into();
    bench.memory.write_note(&one, &mine).unwrap();
    bench.align();
    assert!(read("one.md").contains("Mine") && read("one-2.md").contains("Theirs"));
    assert!(bench.item("one-2").unwrap().clash && !bench.item("one").unwrap().clash);

    // 它删了的归档；像密钥的留在它那里
    std::fs::remove_file(dir.join("one-2.md")).unwrap();
    std::fs::write(dir.join("key.md"), "token: abcdef123456789").unwrap();
    bench.align();
    assert!(bench.item("one-2").unwrap().archived && bench.item("key").is_none());
    assert_eq!(
        bench.heard(),
        ["save one", "save one", "save one-2", "archive one-2"]
    );
    assert_eq!(bench.book().held, [("key.md".to_string(), 1)]);
    assert!(dir.join("key.md").exists());
    // 归档的从它那份里去掉
    let rev = bench.item("one").unwrap().rev;
    bench.tool("memory_archive", json!({ "name": "one", "rev": rev }));
    assert!(!dir.join("one.md").exists() && !read("MEMORY.md").contains("one.md"));
}

#[test]
fn 正写着的不收_静下来再收() {
    let bench = Bench::new();
    bench.open("none");
    let dir = bench.theirs();
    let one = bench.memory.on(&bench.app()).unwrap();
    let has = || bench.memory.whole(&one).get("new").is_some();
    std::fs::write(dir.join("new.md"), file("New", "project", "Text")).unwrap();
    assert!(!bench.memory.align(&one, false).unwrap() && !has());
    let file = std::fs::File::options()
        .write(true)
        .open(dir.join("new.md"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    drop(file);
    assert!(bench.memory.align(&one, false).unwrap() && has());
    assert!(!bench.memory.align(&one, false).unwrap());
}

/// 对话里刚出来「已写入记忆」就点开：那一条已经在了。
#[test]
fn 有人要看时_刚写的不等静下来() {
    let bench = Bench::new();
    let key = bench.open("none").key;
    let root = bench.home.join(".kuai/memory").join(&key);
    assert!(bench.book().items.is_empty() && !root.join("claude").exists());
    let dir = bench.theirs();
    std::fs::write(dir.join("new.md"), file("New", "project", "Text")).unwrap();
    assert_eq!(bench.item("new").unwrap().about, "New");
    std::fs::write(dir.join("other.md"), file("Other", "project", "Text")).unwrap();
    let pick = json!({ "key": key, "name": "other" });
    assert!(bench.ask(method::READ, pick).is_ok());
    assert_eq!(bench.heard(), ["save new", "save other"]);
}

#[test]
fn 它改过的_时间照改的时候() {
    let bench = Bench::new();
    std::fs::write(bench.own().join("a.md"), file("A", "project", "One")).unwrap();
    bench.open("copy");
    let path = bench.theirs().join("a.md");
    let back = |secs: u64| {
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    };
    // 头上写着上一版是谁、什么时候写的，它改正文时照旧留着
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("by: claude") && text.contains("at: "));
    std::fs::write(&path, text.replace("One", "Two")).unwrap();
    back(2_000_000_000);
    assert_eq!(bench.item("a").unwrap().at, 2_000_000_000);
    // 只是又写了一遍、内容没变的不算
    bench.heard();
    std::fs::write(&path, text.replace("One", "Two") + "\n").unwrap();
    back(2_000_000_100);
    assert_eq!(bench.item("a").unwrap().at, 2_000_000_000);
    assert!(bench.heard().is_empty());
}

/// Claude Code 自己的说明要它写完一条再去索引里加一行：写明不用，它改了这几句也不当成新的一条。
#[test]
fn 给它的索引_写明不用改_不提它没有的工具() {
    let bench = Bench::new();
    bench.open("none");
    let one = bench.memory.find("", &bench.app()).unwrap();
    for nth in 0..200 {
        let note = Note {
            name: format!("note-{nth}"),
            about: "很长的一句说明".repeat(12),
            text: "Text".into(),
            ..Note::default()
        };
        bench.memory.write_note(&one, &note).unwrap();
    }
    let dir = bench.theirs();
    let index = std::fs::read_to_string(dir.join("MEMORY.md")).unwrap();
    let made = index.lines().next().unwrap();
    assert!(is_said(made) && !index.contains("memory_"), "{index}");
    let names = index.lines().last().unwrap();
    let place = bench.book().place;
    assert!(place.left == 0 && place.named > 0 && place.named < 200);
    let named: Vec<Item> = (bench.book().items.into_iter())
        .filter(|item| item.named)
        .collect();
    assert_eq!(named.len(), place.named);
    let listed = |item: &Item| names.contains(&item.name);
    assert!(is_said(names) && named.iter().all(listed), "{index}");

    let changed = index
        .replace(made, &format!("{made} Updated."))
        .replace(names, &format!("{names}, deploy"))
        + "- [deploy](deploy.md) — Tag first\n- tag.md — Tag first\n";
    std::fs::write(dir.join("MEMORY.md"), changed).unwrap();
    std::fs::write(dir.join("deploy.md"), file("Tag first", "project", "Tag")).unwrap();
    assert_eq!(
        bench.book().items.len(),
        201,
        "多写的那两行指着文件，不另收"
    );
    let index = std::fs::read_to_string(dir.join("MEMORY.md")).unwrap();
    assert!(index.contains("- deploy.md — Tag first") && !index.contains("Updated."));

    // 别家的说用工具读；存的这条只列名称的说一声
    let told = bench.tool("memory_index", json!({})).text;
    assert!(told.contains("memory_read") && !told.contains(made));
    let rev = bench.item("note-0").unwrap().rev;
    let args = json!({
        "name": "zz", "description": "d", "type": "reference", "text": "Text", "rev": rev
    });
    let told = bench.tool("memory_save", args);
    assert!(told.text.contains("by name only"), "{}", told.text);
    // 找到的比列得下的多
    let told = bench.tool("memory_search", json!({ "query": "note" })).text;
    assert_eq!(told.lines().count(), 21);
    assert!(told.ends_with("180 more. Add words to narrow the search."));
    let ask = json!({ "dir": bench.app(), "query": "note" });
    let found: Book = serde_json::from_value(bench.ask(method::BOOK, ask).unwrap()).unwrap();
    assert_eq!(found.items.len(), 200, "界面上全列");
}

#[test]
fn 长的正文_收进来不截断_新写的才有上限() {
    let bench = Bench::new();
    let long: String = (0..4000).map(|nth| format!("第 {nth} 行\n")).collect();
    let long = long.trim_end();
    assert!(long.len() > 3 * TEXT_MOST);
    let own = bench.own();
    std::fs::write(own.join("plan.md"), file("Plan", "project", long)).unwrap();
    let key = bench.open("copy").key;
    let read = |name: &str| {
        let pick = json!({ "key": key, "name": name });
        let note = bench.ask(method::READ, pick).unwrap();
        serde_json::from_value::<Note>(note).unwrap()
    };
    assert_eq!(read("plan").text, long);
    let dir = bench.theirs();
    std::fs::write(dir.join("log.md"), file("Log", "project", long)).unwrap();
    assert_eq!(read("log").text, long);

    // 人、AI 写的：新的有上限，原来就长的照样能改
    let save = |name: &str, rev: String, text: &str| {
        let args = json!({ "name": name, "description": "d", "type": "project", "text": text, "rev": rev });
        bench.tool("memory_save", args)
    };
    let told = save("new", String::new(), long);
    assert!(told.error && told.text.contains("limited"));
    let text = long.replace("第 9 行", "改了");
    assert!(!save("plan", read("plan").rev(), &text).error);
    assert_eq!(read("plan").text, text);

    // 以前截断过的补上，导入的和它写的都是：正本是短的，它那份、原文件是全的，记着的是这两个对得上。别的不动
    let mut one = bench.memory.on(&bench.app()).unwrap();
    let base = bench
        .home
        .join(".kuai/memory")
        .join(&key)
        .join("claude.json");
    let mut known: Value = private::load(&base);
    let mut mine = read("log");
    for (name, about) in [("plan", "Plan"), ("log", "Log")] {
        let mut note = read(name);
        note.text = long[..long.floor_char_boundary(TEXT_MOST)].to_string();
        bench.memory.write_note(&one, &note).unwrap();
        let text = file(about, "project", long);
        known["notes"][name] = json!([fr_core::mcp::digest_of(&text), note.rev()]);
        std::fs::write(dir.join(format!("{name}.md")), text).unwrap();
        for took in one.took.values_mut().filter(|took| took.name == name) {
            took.rev = note.rev();
        }
    }
    private::save(&base, Some(&known)).unwrap();
    bench.memory.keep(&one).unwrap();
    (mine.name, mine.text) = ("mine".into(), "b".repeat(TEXT_MOST));
    bench.memory.write_note(&one, &mine).unwrap();
    bench.memory.heal();
    assert!(read("plan").text == long && read("log").text == long);
    assert_eq!(read("mine").text, mine.text);
    // 太长收不了的、大得不读的：它那份照留，正本还是上次的，不当成它删了
    for size in [TEXT_KEPT + 1, FILE_MOST as usize + 1] {
        let huge = file("Log", "project", &"a".repeat(size));
        std::fs::write(dir.join("log.md"), &huge).unwrap();
        assert!(read("log").text == long && !bench.item("log").unwrap().archived);
        assert!(std::fs::read_to_string(dir.join("log.md")).unwrap() == huge);
    }
    // 最长的收进来以后，加上头上几行也读得回来
    let most = "b".repeat(TEXT_KEPT);
    std::fs::write(dir.join("log.md"), file("Log", "project", &most)).unwrap();
    assert!(read("log").text == most);
    bench.align();
    assert!(read("log").text == most && dir.join("log.md").exists());
    // 补过的照旧算没改过：再导入不多出一条
    assert_eq!(bench.book().place.fresh, 0);
    let count = bench.book().items.len();
    std::fs::write(own.join("plan.md"), file("Plan", "project", "Short")).unwrap();
    bench
        .ask(method::IMPORT, json!({ "dir": bench.app() }))
        .unwrap();
    assert!(bench.book().items.len() == count && read("plan").text == "Short");
}

#[test]
fn 整理_问完核对过一起写_能撤销_答不对的什么都不动() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let answer = r#"[{"op":"add","name":"tests","type":"feedback","description":"Run tests first",
        "text":"Before a release.","quote":"run the tests first","why":"asked"},
        {"op":"archive","name":"old","why":"done"}]"#;
    let fake = Fake {
        talks: vec![talk("codex/1", at, "please run the tests first")],
        answers: Mutex::new(vec![
            "sorry".into(),
            answer.into(),
            "no".into(),
            "no".into(),
        ]),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    let key = bench.open("none").key;
    let args =
        json!({ "name": "old", "description": "Old", "type": "project", "text": "Old text" });
    bench.tool("memory_save", args);
    let find = || bench.memory.find(&key, "").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let work = |auto: bool| bench.memory.work_out(&find(), &Scope::New, auto, &stop);
    work(false).unwrap();
    assert!(asked.locked().len() == 2 && asked.locked()[0].contains("please run the tests first"));
    assert_eq!(bench.item("tests").unwrap().quote, "run the tests first");
    assert!(bench.item("old").unwrap().archived && find().tidied > 0);
    let undo = |steps: Vec<usize>, accept: bool| {
        let ask = json!({ "key": key, "steps": steps, "accept": accept });
        serde_json::from_value::<Tidied>(bench.ask(method::UNDO, ask).unwrap()).unwrap()
    };
    let undone = undo(Vec::new(), false).steps;
    assert!(undone.iter().all(|step| step.state == StepState::Undone) && undone.len() == 2);
    // 整理过的会话不再看
    work(false).unwrap();
    assert_eq!(asked.locked().len(), 2, "没有新的不问");

    // 模型答不对：不写，也不算整理过
    bench.memory.kept.locked().apply(|kept| {
        for one in &mut kept.projects {
            (one.marks, one.seen, one.tidied) = (BTreeMap::new(), 0, 0);
        }
    });
    assert!(work(false).is_err());
    assert!(find().marks.is_empty() && find().tidied == 0);
    stop.store(true, Ordering::Relaxed);
    assert!(
        work(false).is_err() && asked.locked().len() == 4,
        "取消了不问"
    );
}

#[test]
fn 整理的撤销和采用_又改过的不动() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let answer = r#"[{"op":"add","name":"tests","type":"feedback","description":"Run tests first",
        "text":"Before a release.","quote":"run the tests first"},
        {"op":"add","name":"facts","type":"project","description":"Facts","text":"Known"},
        {"op":"archive","name":"old"}]"#;
    let fake = Fake {
        talks: vec![talk("codex/1", at, "please run the tests first")],
        answers: Mutex::new(vec![answer.into()]),
        ..Fake::default()
    };
    let bench = Bench::with(fake);
    let key = bench.open("none").key;
    let save = |name: &str, text: &str| {
        let rev = bench.item(name).map(|item| item.rev).unwrap_or_default();
        let args = json!({ "name": name, "description": "d", "type": "project", "text": text, "rev": rev });
        assert!(!bench.tool("memory_save", args).error);
    };
    save("old", "Old text");
    assert_eq!(bench.heard(), ["save old"]);
    let one = bench.memory.find(&key, "").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    // 自动的：用户的要求只建议
    bench
        .memory
        .work_out(&one, &Scope::New, true, &stop)
        .unwrap();
    assert!(bench.item("tests").is_none() && bench.item("facts").is_some());
    assert_eq!(bench.heard(), ["archive old", "save facts"]);
    let undo = |steps: Vec<usize>, accept: bool| {
        let ask = json!({ "key": key, "steps": steps, "accept": accept });
        let made: Tidied = serde_json::from_value(bench.ask(method::UNDO, ask).unwrap()).unwrap();
        made.steps.iter().map(|step| step.state).collect::<Vec<_>>()
    };
    use StepState::{Asked, Done, Moved, Undone};
    let place = bench.book().place;
    assert_eq!((place.news, place.asked), (3, 1));
    let shown = bench.ask(method::TIDIED, json!({ "key": key })).unwrap();
    assert_eq!(bench.book().place.news, 0, "看过了");
    let shown: Tidied = serde_json::from_value(shown).unwrap();
    assert!(shown.steps[0].state == Asked && shown.used > 0);
    assert_eq!(undo(vec![0], true), [Done, Done, Done]);
    assert!(bench.item("tests").is_some());
    save("facts", "Changed since");
    assert_eq!(bench.heard(), ["save tests", "save facts"]);
    assert_eq!(undo(Vec::new(), false), [Undone, Moved, Undone]);
    assert_eq!(bench.heard(), ["remove tests", "restore old"]);
    assert!(bench.item("tests").is_none() && bench.item("facts").is_some());
    assert!(!bench.item("old").unwrap().archived);
}

#[test]
fn 同步_没在用的也收也报() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{Fields, Step};
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    let id = here.open("none").key;
    here.save("one", "First");
    assert_eq!(
        here.memory.read_sync().unwrap().items.len(),
        1,
        "没有远端的也同步"
    );
    // 后来加了远端：编号不变
    here.remote("https://x.com/a/b.git");
    assert_eq!(
        (here.book().items.len(), here.book().place.key),
        (1, id.clone())
    );
    let items = here.memory.read_sync().unwrap().items;
    assert_eq!(items[0].key, format!("mem:{id}-one"));

    let put = |from: Option<Fields>, to: Option<Fields>| {
        let step = Step {
            key: items[0].key.clone(),
            from,
            to,
            into: None,
        };
        let swap = Swap {
            step: &step,
            secrets: &BTreeMap::new(),
            folded: &|_| None,
        };
        there.memory.put_sync(&swap)
    };
    let first = items[0].fields.clone();
    assert_eq!(
        put(None, Some(first.clone())).ok().unwrap(),
        Some(first.clone())
    );
    assert_eq!(there.memory.read_sync().unwrap().items[0].fields, first);
    assert!(matches!(put(None, Some(first.clone())), Err(Held::Moved)));
    // 那台也有这个仓库：编号不一样，照地址认得出，同步来的就在里面，也给了 Claude Code
    there.remote("git@x.com:a/b.git");
    there.hears(&here);
    assert_eq!(there.open("none").count, 1);
    let dir = there.theirs();
    assert!(dir.join("one.md").exists());
    let mut second = first.clone();
    second.insert("text".into(), json!("Second"));
    second.insert("pinned".into(), json!(true));
    put(Some(first), Some(second.clone())).ok().unwrap();
    assert!(there.item("one").unwrap().pinned);
    assert!(
        std::fs::read_to_string(dir.join("one.md"))
            .unwrap()
            .contains("Second")
    );
    // 在那台上改，改的是原来的那条，不另写一条
    there.save("one", "Third");
    let back = there.memory.read_sync().unwrap().items;
    assert_eq!((back.len(), &back[0].key), (1, &items[0].key));
    let third = back[0].fields.clone();
    assert_eq!(put(Some(third), None).ok().unwrap(), None);
    assert!(there.item("one").is_none() && !dir.join("one.md").exists());
}

#[test]
fn 开关_使用范围_自动整理各台一份() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{Fields, Step};
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    let put = |from: Option<Fields>, to: Option<Fields>| {
        let step = Step {
            key: "mst:all".into(),
            from,
            to,
            into: None,
        };
        let swap = Swap {
            step: &step,
            secrets: &BTreeMap::new(),
            folded: &|_| None,
        };
        there.memory.put_set(&swap)
    };
    let set = |bench: &Bench| bench.memory.read_set().map(|item| item.fields);
    assert!(set(&here).is_none(), "没开过的不记，不会盖掉别处的");
    here.ask(method::SWITCH, json!({ "on": true, "take": "none" }))
        .unwrap();
    here.ask(
        method::SWITCH,
        json!({ "range": "picked", "list": ["aa", "bb"] }),
    )
    .unwrap();
    here.ask(
        method::SETUP,
        json!({ "auto": true, "every": 12, "floor": 40 }),
    )
    .unwrap();
    let all = set(&here);
    assert!(put(None, all.clone()).ok().unwrap() == all && set(&there) == all);
    let shelf = there.shelf();
    assert!(shelf.on && shelf.range == Range::Picked && shelf.picked == ["aa", "bb"]);
    assert!(shelf.setup.auto && (shelf.setup.every, shelf.setup.floor) == (12, 40));
    // 在这台上改过了的重来；别处关了，这台也关
    assert!(matches!(put(None, all.clone()), Err(Held::Moved)));
    assert!(put(all, None).ok().unwrap().is_none());
    assert!(!there.shelf().on && !there.shelf().setup.auto);
}

#[test]
fn 换了远端_别的主机上的不会当成删了() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://old.test/me/web");
        bench.open("none");
    }
    here.save("one", "First");
    there.takes(&here);
    assert_eq!(there.item("one").unwrap().host, "host-m1");
    here.remote("https://new.test/me/web");
    assert!(here.item("one").is_some());
    here.save("two", "Second");
    there.takes(&here);
    assert!(there.item("one").is_some() && there.item("two").is_some());
    // 那台也换了，还是同一个
    there.remote("https://new.test/me/web");
    there.save("three", "Third");
    here.takes(&there);
    assert_eq!(here.book().items.len(), 3);
}

#[test]
fn 几套配置指着同一个目录_只算一份() {
    let bench = Bench::new();
    let own = bench.own();
    std::fs::write(own.join("MEMORY.md"), "- [a](a.md)\n").unwrap();
    std::fs::write(own.join("a.md"), file("About a", "project", "Text a")).unwrap();
    let place = bench.shelf().projects.remove(0);
    assert_eq!((place.own, place.own_tokens), (1, tokens("- [a](a.md)\n")));
}

#[test]
fn 使用范围_排除的和选着的各存各的() {
    let bench = Bench::new();
    let other = bench.home.join("more/api/.git");
    std::fs::create_dir_all(&other).unwrap();
    let api = bench.home.join("more/api").to_string_lossy().into_owned();
    bench.open("none");
    bench.save("one", "First");
    assert!(bench.memory.carries(&api, "codex") && bench.memory.carries(&bench.app(), "codex"));
    let set = |ask: Value| -> Shelf {
        serde_json::from_value(bench.ask(method::SWITCH, ask).unwrap()).unwrap()
    };
    let shelf = set(json!({ "dir": api, "used": false }));
    assert_eq!((shelf.skip.len(), shelf.picked.len()), (1, 0));
    assert!(!bench.memory.carries(&api, "codex") && bench.memory.carries(&bench.app(), "codex"));
    // 头一次选「仅所选项目」：带上有内容的
    let shelf = set(json!({ "range": "picked" }));
    assert_eq!(shelf.picked, [bench.book().place.key]);
    assert!(!bench.memory.carries(&api, "codex") && bench.memory.carries(&bench.app(), "codex"));
    let shelf = set(json!({ "dir": api, "used": true }));
    assert_eq!(shelf.picked.len(), 2);
    set(json!({ "list": [] }));
    assert!(!bench.memory.carries(&bench.app(), "codex") && bench.memory.any());
    assert_eq!(bench.book().items.len(), 1, "内容还在");
    // 换回来，排除的还是原来那个
    let shelf = set(json!({ "range": "all" }));
    assert_eq!(shelf.skip.len(), 1);
    assert!(!bench.memory.carries(&api, "codex") && bench.memory.carries(&bench.app(), "codex"));
    // 开关里的 AI 动不了
    let ask = json!({ "range": "all" });
    assert!(
        bench
            .memory
            .request(method::SWITCH, ask, Some("codex"))
            .is_err()
    );
}

#[test]
fn 后来用上的项目_照开总开关时选的导入() {
    let bench = Bench::new();
    bench.open("copy");
    let own = bench.own();
    std::fs::write(own.join("a.md"), file("About a", "project", "Text a")).unwrap();
    // 头一次开会话
    assert!(!bench.tool("memory_index", json!({})).error);
    assert_eq!(bench.item("a").unwrap().by, "claude");
}

#[test]
fn 和别的项目共用_合起来看_分开以后各归各的() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.open("none");
        bench.save("same", "Same text");
        bench.save(
            "goals",
            &format!("Goals of {}", bench.memory.around.projects.machine()),
        );
    }
    there.save("extra", "Extra");
    here.hears(&there);
    there.hears(&here);
    let peers = |bench: &Bench| -> Peers {
        serde_json::from_value(
            bench
                .ask(method::PEERS, json!({ "dir": bench.app() }))
                .unwrap(),
        )
        .unwrap()
    };
    let one = peers(&here).list.remove(0);
    assert!(!one.on && one.near && !one.here && one.host == "host-m2");
    let share = |with: Value| {
        here.ask(method::SHARE, json!({ "dir": here.app(), "with": with }))
            .unwrap();
    };
    share(json!([["m2", one.dir]]));
    assert!(peers(&here).list[0].on && !peers(&here).list[0].sure);
    let with = || here.book().place.seats.split_off(1);
    assert_eq!((with().len(), &*with()[0].host), (1, "host-m2"));
    // 那台的内容要同步过来才有；没有远端的，共用了才同步
    let sent = |bench: &Bench| bench.memory.read_sync().unwrap().items.len();
    assert_eq!(sent(&here), 2);
    for row in here.memory.around.projects.read_sync().unwrap() {
        let to = row.fields["id"].as_str().unwrap().to_string();
        let from = row.key.trim_start_matches("prj:to-").to_string();
        there.memory.around.projects.join(&to, &from).unwrap();
    }
    assert_eq!(sent(&there), 3);
    let theirs = there.book().place.key;
    let items = there.memory.read_sync().unwrap().items;
    for item in items.into_iter().filter(|item| item.key.contains(&theirs)) {
        let step = fr_core::ledger::Step {
            key: item.key.clone(),
            from: None,
            to: Some(item.fields),
            into: None,
        };
        let swap = crate::replica::homes::Swap {
            step: &step,
            secrets: &BTreeMap::new(),
            folded: &|_| None,
        };
        assert!(here.memory.put_sync(&swap).is_ok());
    }
    // 内容一样的算一条，同名不一样的分得清
    let names: BTreeSet<String> = here
        .book()
        .items
        .into_iter()
        .map(|item| item.name)
        .collect();
    let twin = format!("goals-{}", &theirs[..4]);
    let want = ["same", "goals", "extra", &twin].map(String::from);
    assert_eq!(names, BTreeSet::from(want));
    let read = here.tool("memory_read", json!({ "name": twin })).text;
    assert!(read.contains("Goals of m2"));
    // 改哪条写回哪条，新的写在自己的下面
    here.save(&twin, "Changed");
    assert_eq!(
        here.memory.raw(&theirs).get("goals").unwrap().text,
        "Changed"
    );
    here.save("same", "Same, changed");
    assert_eq!(
        here.memory.raw(&theirs).get("same").unwrap().text,
        "Same, changed"
    );
    let state = json!({ "key": here.book().place.key, "names": ["extra"], "act": "pin" });
    here.ask(method::CHANGE, state).unwrap();
    assert!(here.memory.raw(&theirs).state.pinned.contains("extra"));
    assert!(here.theirs().join("extra.md").exists());

    share(json!([]));
    let names: BTreeSet<String> = here
        .book()
        .items
        .into_iter()
        .map(|item| item.name)
        .collect();
    assert_eq!(names, BTreeSet::from(["same", "goals"].map(String::from)));
    assert!(with().is_empty() && !here.theirs().join("extra.md").exists());
    assert_eq!(here.memory.raw(&theirs).notes.len(), 3, "那边的还在");
}

#[test]
fn 自动共用的分开_各台写的跟着各台() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.save("mine", "Mine");
    there.takes(&here);
    there.save("theirs", "Theirs");
    here.takes(&there);
    here.hears(&there);
    assert_eq!(here.book().items.len(), 2);
    assert_eq!(here.book().place.seats.len(), 2);
    here.ask(method::SHARE, json!({ "dir": here.app(), "with": [] }))
        .unwrap();
    let names = |bench: &Bench| -> Vec<String> {
        bench
            .book()
            .items
            .into_iter()
            .map(|item| item.name)
            .collect()
    };
    assert_eq!(names(&here), ["mine"]);
    // 那台听说以后自己的也搬过去，还在用
    let row = here.memory.around.projects.read_sync().unwrap().remove(0);
    let step = fr_core::ledger::Step {
        key: row.key,
        from: None,
        to: Some(row.fields),
        into: None,
    };
    let swap = crate::replica::homes::Swap {
        step: &step,
        secrets: &BTreeMap::new(),
        folded: &|_| None,
    };
    assert!(there.memory.around.projects.put_sync(&swap).is_ok());
    assert_eq!(names(&there), ["theirs"]);
    assert!(there.memory.carries(&there.app(), "codex"));
}

#[test]
fn 别的主机写的说一声() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.save("log", "Logs are in /var/log/app");
    here.save("tool", "Use pnpm");
    there.takes(&here);
    let read = |name: &str| there.tool("memory_read", json!({ "name": name })).text;
    assert!(read("log").contains("host-m1") && !read("tool").contains("host-m1"));
    // Claude Code 那份里也有，它改了收回来不带那一句
    let path = there.theirs().join("log.md");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("> [Kuai]"));
    std::fs::write(&path, text.replace("app", "web")).unwrap();
    there.align();
    let id = there.book().place.key;
    let note = there.memory.raw(&id).get("log").cloned().unwrap();
    assert_eq!(
        (&*note.text, &*note.host),
        ("Logs are in /var/log/web", "m2")
    );

    // AI 存的时候就能说只用于这台
    let args = json!({
        "name": "port", "description": "Port", "type": "project", "text": "3000", "only_here": true
    });
    here.tool("memory_save", args);
    assert_eq!(here.item("port").unwrap().only, "m1");
}

/// 两台各改了一份：后改的留下，被盖掉的那台标出来，看得到、能换回；一台接着另一台改的不算。
#[test]
fn 两台各改了一份_被盖掉的能看_能恢复() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.save("deploy", "Run make deploy");
    there.takes(&here);
    // 接着改的，改了两次才收到
    there.save("deploy", "Run make ship");
    there.save("deploy", "Run make ship, then check the page");
    here.takes(&there);
    assert_eq!(here.item("deploy").unwrap().others, 0);

    here.save("deploy", "Run just deploy");
    there.save("deploy", "Run the deploy workflow");
    here.takes(&there);
    let item = here.item("deploy").unwrap();
    assert_eq!(item.others, 1);
    assert_eq!(there.item("deploy").unwrap().others, 0);
    let key = here.book().place.key;
    let pick = json!({ "key": key, "name": "deploy" });
    let read = || -> Opened {
        serde_json::from_value(here.ask(method::READ, pick.clone()).unwrap()).unwrap()
    };
    let opened = read();
    assert_eq!(opened.note.text, "Run the deploy workflow");
    assert_eq!(
        (&*opened.others[0].note.text, &*opened.writer),
        ("Run just deploy", "host-m2")
    );
    // 给 AI 看的、Claude Code 那份里没有版本的来历
    assert!(
        !here
            .tool("memory_read", json!({ "name": "deploy" }))
            .text
            .contains("past:")
    );
    assert!(
        !std::fs::read_to_string(here.theirs().join("deploy.md"))
            .unwrap()
            .contains("past:")
    );

    // 在另一台上也看得到；在哪台上恢复、不要都一样
    there.takes(&here);
    assert_eq!(there.item("deploy").unwrap().others, 1);
    let same = json!({ "key": there.book().place.key, "name": "deploy" });
    let seen: Opened =
        serde_json::from_value(there.ask(method::READ, same.clone()).unwrap()).unwrap();
    assert_eq!(
        (&*seen.others[0].note.text, seen.others[0].writer.is_empty()),
        ("Run just deploy", false)
    );

    let settle = |id: &str, take: bool| {
        let mut ask = pick.clone();
        (ask["id"], ask["take"]) = (json!(id), json!(take));
        here.memory.request(method::SETTLE, ask, None)
    };
    settle(&opened.others[0].id, true).unwrap();
    let now = read();
    assert_eq!((&*now.note.text, now.others.len()), ("Run just deploy", 0));
    assert!(settle(&opened.others[0].id, false).is_err());
    // 换回来的是从那台的改来的：那台收到不算各改了一份
    there.takes(&here);
    assert_eq!(there.item("deploy").unwrap().others, 0);
    assert_eq!(there.item("deploy").unwrap().rev, now.note.rev());

    // 不要了；整条删掉的，几份一起没了
    here.save("deploy", "A");
    there.save("deploy", "B");
    here.takes(&there);
    there.takes(&here);
    let mut drop = same.clone();
    (drop["id"], drop["take"]) = (json!(read().others[0].id), json!(false));
    there.memory.request(method::SETTLE, drop, None).unwrap();
    here.takes(&there);
    assert_eq!((&*read().note.text, read().others.len()), ("B", 0));
    here.save("deploy", "C");
    there.save("deploy", "D");
    here.takes(&there);
    // 内容一样的几份一起了结
    there.takes(&here);
    here.save("deploy", "C");
    there.save("deploy", "F");
    here.takes(&there);
    assert_eq!(read().others.len(), 2);
    settle(&read().others[0].id, true).unwrap();
    assert_eq!((&*read().note.text, read().others.len()), ("C", 0));
    there.takes(&here);
    assert_eq!(there.item("deploy").unwrap().others, 0);
    here.save("deploy", "H");
    there.save("deploy", "G");
    here.takes(&there);
    assert_eq!(read().others.len(), 1);
    let remove = json!({ "key": key, "names": ["deploy"], "act": "remove" });
    here.ask(method::CHANGE, remove).unwrap();
    here.save("deploy", "E");
    assert_eq!(here.item("deploy").unwrap().others, 0);
}

/// 只用于一台的也同步：别的主机列得出来、改得了，给 AI 看的里面没有；它要用那个名称时换一个。
#[test]
fn 只用于一台的_别的主机列得出来_不给_ai_看() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.save("port", "3000");
    there.theirs();
    there.takes(&here);
    assert!(there.theirs().join("port.md").exists());
    let change = |bench: &Bench, host: &str| {
        let key = bench.book().place.key;
        let ask = json!({ "key": key, "names": ["port"], "act": "only", "host": host });
        bench.ask(method::CHANGE, ask).unwrap();
    };
    change(&here, api::HERE);
    there.takes(&here);
    let item = there.item("port").unwrap();
    assert_eq!((&*item.only, &*item.only_name), ("m1", "host-m1"));
    assert!(there.tool("memory_read", json!({ "name": "port" })).error);
    assert!(!there.tool("memory_index", json!({})).text.contains("port"));
    assert!(!there.theirs().join("port.md").exists());
    assert_eq!((there.book().place.count, here.book().place.count), (0, 1));
    // 在那台上看的样子，这台也答得出
    here.hears(&there);
    assert_eq!(here.shelf_on("m2").projects[0].count, 0);
    // 它自己要记同名的：另起一条，不盖掉
    there.save("port", "8080");
    assert_eq!(there.book().items.len(), 2);
    let theirs = there.item("port-2").unwrap();
    assert!(theirs.only.is_empty());
    std::fs::write(
        there.theirs().join("port.md"),
        file("Port", "project", "9090"),
    )
    .unwrap();
    there.align();
    assert!(there.item("port-3").is_some() && !there.theirs().join("port.md").exists());
    // 别的主机上改成各台都用，写的那台跟着
    change(&there, "");
    here.takes(&there);
    assert!(here.item("port").unwrap().only.is_empty());
    assert_eq!(here.book().items.len(), 3);
}

/// 没有远端的也同步，编号带着主机，不会混；别的主机上照那台的目录列，那台没连着也看得到、改得了。
#[test]
fn 别的主机上的项目_照它的目录列_离线也能改() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.open("none");
    }
    there.save("note", "Written on m2");
    here.hears(&there);
    here.takes(&there);
    assert_eq!(here.shelf().projects.len(), 1, "那台的不混进这台的");
    let far = here.shelf_on("m2");
    let place = &far.projects[0];
    assert_eq!((place.count, &*place.seats[0].host), (1, "host-m2"));
    assert_eq!(place.dir, there.book().place.dir);
    assert_eq!(here.shelf_on(EVERY).projects.len(), 2);
    // 离线时改了，那台上线后跟着
    let rev = {
        let ask = json!({ "key": place.key, "on": "m2" });
        let book: Book = serde_json::from_value(here.ask(method::BOOK, ask).unwrap()).unwrap();
        book.items[0].rev.clone()
    };
    let save = json!({
        "key": place.key, "name": "note", "about": "About", "text": "Edited on m1", "rev": rev
    });
    here.ask(method::SAVE, save).unwrap();
    there.takes(&here);
    let text = there.tool("memory_read", json!({ "name": "note" })).text;
    assert!(text.contains("Edited on m1"), "{text}");
    // 排除别的主机上的：名单里写得出它叫什么、在哪台
    let skip = json!({ "used": false, "key": place.key });
    here.ask(method::SWITCH, skip).unwrap();
    let named = here.shelf().named;
    assert_eq!(
        (named.len(), &*named[0].hosts),
        (1, &["host-m2".to_string()][..])
    );
}

/// 关掉一家程序：它的新会话不带，别家照常；别的主机跟着。
#[test]
fn 程序的开关_各台一份() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    here.open("none");
    here.save("one", "First");
    let switch = |program: &str, used: bool| {
        let ask = json!({ "program": program, "used": used });
        let shelf: Shelf = serde_json::from_value(here.ask(method::SWITCH, ask).unwrap()).unwrap();
        shelf.off
    };
    assert_eq!(switch("codex", false), ["codex"]);
    assert!(!here.memory.carries(&here.app(), "codex"));
    assert!(here.memory.carries(&here.app(), "opencode"));
    assert!(
        here.tool("memory_index", json!({})).error,
        "开着的会话也不再用"
    );
    assert!(here.memory.for_claude(&here.app()).is_some());
    switch("claude", false);
    assert!(here.memory.for_claude(&here.app()).is_none());
    let item = here.memory.read_set().unwrap();
    let step = fr_core::ledger::Step {
        key: item.key,
        from: None,
        to: Some(item.fields),
        into: None,
    };
    let swap = crate::replica::homes::Swap {
        step: &step,
        secrets: &BTreeMap::new(),
        folded: &|_| None,
    };
    there.memory.put_set(&swap).ok().unwrap();
    assert_eq!(there.shelf().off, ["claude", "codex"]);
    assert_eq!(switch("codex", true), ["claude"]);
    assert!(!here.tool("memory_index", json!({})).error);
}

/// 手动整理：连得上的主机上的会话一起，写完告诉它整理到哪；只在一台上成立的改成仅那台。
#[test]
fn 整理时连别的主机上的会话一起() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let ops = json!([
        { "op": "add", "name": "logs", "type": "project", "description": "Where logs are",
          "text": "Logs are in /srv/logs", "only_on": "host-m2", "why": "Asked" },
        { "op": "add", "name": "tests", "type": "project", "description": "Run tests",
          "text": "Run the tests first", "only_on": "somewhere", "why": "Asked" },
    ]);
    let fake = |id: &str, said: &str| Fake {
        talks: vec![talk(id, at, said)],
        answers: Mutex::new(vec![ops.to_string()]),
        ..Fake::default()
    };
    let (mine, theirs) = (
        fake("codex/1", "run tests"),
        fake("claude/2", "logs are in /srv/logs"),
    );
    let (asked, not) = (mine.asked.clone(), theirs.asked.clone());
    let (here, there) = (Bench::with(mine), Bench::on("m2", theirs));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.reaches(&there);
    // 用上过的才数
    there.tool("memory_index", json!({}));
    there.memory.count_talks();
    let seats = here.book().place.seats;
    assert_eq!((seats.len(), seats[1].talks, seats[1].live), (2, 1, true));
    let tidy = fr_core::memory::Tidy {
        dir: here.app(),
        scope: Scope::New,
        ..Default::default()
    };
    here.memory.launch(tidy, false, false).unwrap();
    while here.memory.tidying.run().is_some() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let prompt = asked.locked().join("\n");
    assert!(
        prompt.contains("/srv/logs") && prompt.contains("host-m2"),
        "{prompt}"
    );
    assert!(not.locked().is_empty(), "只由这台问模型");
    let only = |name: &str| here.item(name).unwrap().only;
    assert_eq!((&*only("logs"), &*only("tests")), ("m2", ""));
    // 那台的也算整理过了
    let one = there.memory.find("", &there.app()).unwrap();
    assert_eq!((one.marks.len(), one.tidied > 0), (1, true));
    assert_eq!(there.memory.tidying.waiting(&one.id), 0);
}

/// 一批一条的回答。
fn adds(name: &str) -> String {
    json!([{ "op": "add", "name": name, "type": "project", "description": format!("About {name}"),
             "text": name, "why": "asked" }])
    .to_string()
}

impl Bench {
    /// 整理新的会话，等它做完（`then` 是开始以后做什么）。
    fn tidy(&self, then: impl FnOnce()) -> Place {
        let ask = fr_core::memory::Tidy {
            dir: self.app(),
            scope: Scope::New,
            ..Default::default()
        };
        self.memory.launch(ask, false, false).unwrap();
        then();
        self.until("做完", |run| run.is_none());
        self.book().place
    }

    /// 做完以后在后台重新列过会话了。
    fn caught_up(&self, past: u64) -> super::One {
        let since = Instant::now();
        loop {
            let one = self.memory.find("", &self.app()).unwrap();
            if one.seen > past {
                return one;
            }
            assert!(since.elapsed() < Duration::from_secs(20), "{}", one.seen);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn until(&self, what: &str, is: impl Fn(Option<&Run>) -> bool) {
        let since = Instant::now();
        while !is(self.memory.tidying.run().as_ref()) {
            assert!(since.elapsed() < Duration::from_secs(20), "没等到：{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// 五个会话从旧到新分三批，第二批没答成：第一批留着，会话各记各的，接着整理只看剩下的。
#[test]
fn 整理到一半没成_做完的批留着_下次接着整理剩下的() {
    use super::tidy::tests::{Fake, long};
    let _zh = i18n::scoped(Some(i18n::Lang::Zh));
    let at = fr_core::store::now_ms();
    let talks = (0..5).map(|n| long(&format!("codex/{n}"), at - n * 1000, &format!("said {n}")));
    let fake = Fake {
        talks: talks.collect(),
        // 第二批答了两次都不成样子
        answers: Mutex::new(
            [&*adds("one"), "no", "no", &adds("two"), &adds("three")]
                .map(String::from)
                .into(),
        ),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    bench.open("none");
    let place = bench.tidy(|| ());
    let why = "整理未完成：第 2 批，模型返回的内容无法识别。已完成的 1 批已保存。";
    assert_eq!((&*place.trouble, place.halted, place.news), (why, true, 1));
    assert!(bench.item("one").is_some() && place.tidied > 0);
    let one = bench.memory.find("", &bench.app()).unwrap();
    assert_eq!(one.marks.keys().collect::<Vec<_>>(), ["codex/3", "codex/4"]);
    bench.caught_up(0);
    assert_eq!(bench.memory.tidying.waiting(&one.id), 3);
    // 结果里写着为什么停的；看过了也一直写着，接着整理完才不写
    let result = |bench: &Bench| -> Tidied {
        let made = bench
            .ask(method::TIDIED, json!({ "dir": bench.app() }))
            .unwrap();
        serde_json::from_value(made).unwrap()
    };
    let made = result(&bench);
    assert_eq!((&*made.trouble, made.left, made.steps.len()), (why, 3, 1));
    let place = bench.book().place;
    assert_eq!((&*place.trouble, place.halted, place.news), (why, true, 0));

    let before = asked.locked().len();
    let place = bench.tidy(|| ());
    let prompts = asked.locked()[before..].to_vec();
    assert_eq!(prompts.len(), 2);
    assert!(
        !prompts
            .iter()
            .any(|one| one.contains("said 4") || one.contains("said 3"))
    );
    assert!(prompts[0].contains("said 2") && prompts[1].contains("said 0"));
    assert!(place.trouble.is_empty() && !place.halted);
    assert!(result(&bench).trouble.is_empty() && bench.item("three").is_some());
    // 剩几个不等重新列就减了；都看过了的以后不用再找以前的
    assert_eq!(bench.memory.tidying.waiting(&one.id), 0);
    bench.caught_up(at / 1000 - 1);
}

/// 一个长会话分几段，都看；停在半路的从那一段接着，又聊了的只看新的。剩几个照会话数，不照段数。
#[test]
fn 长的会话分几段都看_停在半路从那一段接着() {
    use super::tidy::tests::{Fake, long};
    let at = fr_core::store::now_ms();
    let (talk, one) = long("codex/1", at, "said");
    let turn = |nth: u64| {
        let text = format!("turn {nth}. {}", "word ".repeat(390));
        fr_core::agent::Item {
            id: nth.to_string(),
            at: at - 70_000 + nth * 1000,
            body: fr_core::agent::Body::User {
                text,
                images: Vec::new(),
            },
            ..one[0].clone()
        }
    };
    let fake = Fake {
        talks: vec![(talk, (1..=60).map(turn).collect())],
        answers: Mutex::new(vec![adds("one"), "no".into(), "no".into(), adds("two")]),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    bench.open("none");
    let seen = |prompt: &str| -> Vec<u64> {
        let told = |nth: &u64| prompt.contains(&format!("turn {nth}. "));
        (1..=60).filter(told).collect()
    };
    let place = bench.tidy(|| ());
    assert!(place.halted, "第二批没答成");
    let first = seen(&asked.locked()[0]);
    assert!(
        first[0] == 1 && first.len() > 20 && first.len() < 60,
        "{first:?}"
    );
    assert_eq!(first.len() as u64, *first.last().unwrap(), "中间的不跳过");
    let one = bench.memory.find("", &bench.app()).unwrap();
    let (turns, until) = one.marks["codex/1"];
    assert_eq!((turns, until), (first.len(), turn(first.len() as u64).at));
    bench.caught_up(0);
    assert_eq!(bench.memory.tidying.waiting(&one.id), 1);
    assert_eq!(bench.memory.tidied(&one).left, 1, "一个会话，不是几段");

    let before = asked.locked().len();
    let place = bench.tidy(|| ());
    assert!(!place.halted, "{}", place.trouble);
    let rest: Vec<u64> = (asked.locked()[before..].iter())
        .flat_map(|one| seen(one))
        .collect();
    let left: Vec<u64> = (first.len() as u64 + 1..=60).collect();
    assert_eq!(rest, left);
    let one = bench.memory.find("", &bench.app()).unwrap();
    assert_eq!(one.marks["codex/1"], (60, at));
    assert!(bench.memory.fresh_talks(&one).is_empty());
}

/// 第一批就没成的：什么都没写，上次的结果还在。
#[test]
fn 头一批就没成_上次的结果留着() {
    use super::tidy::tests::{Fake, talk};
    let _zh = i18n::scoped(Some(i18n::Lang::Zh));
    let at = fr_core::store::now_ms();
    let fake = Fake {
        talks: vec![talk("codex/1", at, "one")],
        answers: Mutex::new(vec![adds("one")]),
        ..Fake::default()
    };
    let bench = Bench::with(fake);
    bench.open("none");
    bench.tidy(|| ());
    bench.caught_up(0);
    bench.memory.kept.locked().apply(|kept| {
        for one in &mut kept.projects {
            (one.marks, one.seen) = (BTreeMap::new(), 0);
        }
    });
    let place = bench.tidy(|| ());
    assert_eq!(
        (&*place.trouble, place.halted),
        ("整理未完成：no answer", false)
    );
    let one = bench.memory.find("", &bench.app()).unwrap();
    assert!(one.marks.is_empty() && bench.memory.fresh_talks(&one).len() == 1);
    let made = bench.memory.tidied(&one);
    assert!(made.steps.len() == 1 && made.trouble.is_empty());
}

/// 在做的时候看得到：分几批、各看哪几个会话、写出了什么；取消马上停，做完的批留着。
#[test]
fn 整理时看得到做到哪_取消马上停() {
    use super::tidy::tests::{Fake, long};
    let _zh = i18n::scoped(Some(i18n::Lang::Zh));
    let at = fr_core::store::now_ms();
    let talks = (0..4).map(|n| long(&format!("codex/{n}"), at - n * 1000, "said"));
    let fake = Fake {
        talks: talks.collect(),
        answers: Mutex::new(vec![adds("one"), adds("two")]),
        hangs: 2,
        ..Fake::default()
    };
    let bench = Bench::with(fake);
    bench.open("none");
    let place = bench.tidy(|| {
        let wrote = |run: Option<&Run>| {
            run.is_some_and(|run| run.parts.get(1).is_some_and(|part| !part.ops.is_empty()))
        };
        bench.until("第二批写出一处", wrote);
        let run = bench.memory.tidying.run().unwrap();
        assert!(run.since > 0 && run.called == "Codex" && run.using.is_some());
        let [first, second] = &run.parts[..] else {
            panic!("{run:?}")
        };
        assert_eq!((run.done, run.all), (1, 2));
        assert_eq!(
            (first.state, second.state),
            (PartState::Done, PartState::Writing)
        );
        assert_eq!((first.talks.len(), first.talks[0].turns), (2, 14));
        assert_eq!(&*first.talks[0].title, "Title");
        let shown = |part: &Part| (part.ops[0].kind, part.ops[0].about.clone());
        assert_eq!(shown(first), (StepKind::Add, "About one".into()));
        assert_eq!(shown(second), (StepKind::Add, "About two".into()));
        // 正在整理的不给撤销
        let undo = json!({ "key": run.key });
        let err = bench.ask(method::UNDO, undo).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
        bench.ask(method::CANCEL, json!({})).unwrap();
    });
    assert_eq!(
        (&*place.trouble, place.halted),
        ("整理已取消，已完成的 1 批已保存", true)
    );
    assert!(
        bench.item("one").is_some() && bench.item("two").is_none(),
        "没做完的不写"
    );
}

/// 自动的一次最多五批：排不进的下次还在，一直有会话在聊也不会漏。手动的看完为止。
#[test]
fn 排不进这一次的_下次还在() {
    use super::tidy::tests::{Fake, long, talk};
    let at = fr_core::store::now_ms();
    let mut talks: Vec<_> = (0..13)
        .map(|n| {
            long(
                &format!("codex/{n}"),
                at - 60_000 - n * 1000,
                &format!("said {n}."),
            )
        })
        .collect();
    // 排在最前面的一直在聊：看过以后又写了
    talks.insert(0, talk("codex/now", at, "still talking"));
    let fake = Fake {
        talks,
        answers: Mutex::new(vec!["[]".into(); 7]),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    bench.open("none");
    let find = || bench.memory.find("", &bench.app()).unwrap();
    let ask = fr_core::memory::Tidy {
        dir: bench.app(),
        scope: Scope::New,
        ..Default::default()
    };
    bench.memory.launch(ask, true, false).unwrap();
    bench.until("做完", |run| run.is_none());
    assert_eq!(asked.locked().len(), 5);
    let left: Vec<u64> = (bench.memory.fresh_talks(&find()).iter())
        .map(|talk| talk.updated)
        .collect();
    assert!(!left.is_empty() && bench.memory.tidied(&find()).left == left.len());
    let oldest = left.iter().min().unwrap() / 1000;
    let seen = bench.caught_up(0).seen;
    assert!(seen <= oldest, "{seen} {oldest}");
    bench.tidy(|| ());
    let rest = asked.locked()[5..].join("");
    assert!(
        rest.contains("still talking") && rest.contains("said 1.") && !rest.contains("said 12."),
        "只看剩下的"
    );
    assert!(bench.memory.fresh_talks(&find()).is_empty());
    bench.caught_up(oldest);
}

impl Bench {
    /// 项目里放一个文件。
    fn file(&self, path: &str, text: &str) {
        let path = self.home.join("app").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut all = vec![
            "-c",
            "user.name=Mochi",
            "-c",
            "user.email=mochi@example.com",
        ];
        all.extend(args);
        let out = fr_core::git::command(&self.home.join("app"), &all)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn tidied(&self) -> Tidied {
        let one = self.memory.find("", &self.app()).unwrap();
        self.memory.tidied(&one)
    }
}

/// 看完会话再把各条通看一遍：刚记下的也在里面，项目说明、提交、没有了的文件都给它对照。
#[test]
fn 看完会话再通看_过时的归档_重叠的合并() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let heard = json!([
        { "op": "add", "name": "fresh", "type": "project", "description": "Fresh", "text": "New" },
        { "op": "add", "name": "brief", "type": "project", "description": "Brief", "text": "Gone soon" },
        { "op": "edit", "name": "release", "type": "project", "description": "How to release",
          "text": "Edited", "why": "asked" },
        { "op": "doubt", "name": "titlebar", "why": "Shipped last week" },
    ]);
    let verdicts = json!([
        { "op": "keep", "name": "fresh" },
        { "op": "archive", "name": "brief", "why": "Nothing new" },
        { "op": "archive", "name": "release", "why": "In the instructions" },
        { "op": "archive", "name": "titlebar", "why": "Done" },
        { "op": "edit", "name": "ports", "type": "project", "description": "Ports: 8080 and 9090",
          "text": "The proxy takes 80.", "why": "Merged" },
        { "op": "archive", "name": "port-two", "into": "ports", "why": "Same subject" },
    ]);
    let fake = Fake {
        talks: vec![talk("codex/1", at, "how to release")],
        answers: Mutex::new(vec![heard.to_string()]),
        verdicts: Mutex::new(vec![verdicts.to_string()]),
        ..Fake::default()
    };
    let (asked, reviewed) = (fake.asked.clone(), fake.reviewed.clone());
    let bench = Bench::with(fake);
    bench.git(&["init", "-q"]);
    bench.file("CLAUDE.md", "Always run the formatter.");
    bench.file("CHANGELOG.md", "## 1.0\n\n- Added the titlebar\n");
    bench.file("docs/kept.md", "x");
    bench.git(&["add", "-A"]);
    bench.git(&["commit", "-qm", "Ship the titlebar"]);
    bench.open("none");
    for (name, text) in [
        ("release", "How to release"),
        ("titlebar", "Waiting for a decision, see `other/place.md`"),
        ("ports", "8080, see `docs/gone.md` and `docs/kept.md`"),
        ("port-two", "9090"),
    ] {
        bench.save(name, text);
    }
    let place = bench.tidy(|| ());
    assert!(asked.locked()[0].contains("- titlebar — About titlebar"));
    let prompts = reviewed.locked().clone();
    let [prompt] = &prompts[..] else {
        panic!("{prompts:?}")
    };
    for part in [
        "Always run the formatter.",
        "Ship the titlebar",
        "Added the titlebar",
        "\"doubt\":\"Shipped last week\"",
        "\"missing\":[\"docs/gone.md\"]",
        "\"fresh\":{",
    ] {
        assert!(prompt.contains(part), "{part}\n{prompt}");
    }
    assert!(
        !prompt.contains("\"other/place.md\"]"),
        "不像从项目根写起的不算"
    );

    let live = bench.book().items.into_iter().filter(|item| !item.archived);
    let live: BTreeSet<String> = live.map(|item| item.name).collect();
    assert!(live.iter().eq(["fresh", "ports"]), "{live:?}");
    assert!(
        bench.item("brief").is_none(),
        "这次新增又归档的，等于没动过"
    );
    let made = bench.tidied();
    let steps: Vec<_> = (made.steps.iter())
        .map(|step| (step.name.as_str(), step.kind, step.into.as_str()))
        .collect();
    use StepKind::{Add, Archive, Edit};
    assert_eq!(
        steps,
        [
            ("fresh", Add, ""),
            ("release", Archive, ""),
            ("titlebar", Archive, ""),
            ("ports", Edit, ""),
            ("port-two", Archive, "ports"),
        ]
    );
    assert_eq!(place.news, 5);
    let one = bench.memory.find("", &bench.app()).unwrap();
    assert!(one.reviewed > 0);
    // 先改过再归档的，留着的是原来的；撤销照样放得回去
    let text = |name: &str| bench.memory.whole(&one).get(name).unwrap().text.clone();
    assert!(text("release") == "How to release");
    let undone = bench
        .ask(method::UNDO, json!({ "dir": bench.app(), "key": one.id }))
        .unwrap();
    let undone: Tidied = serde_json::from_value(undone).unwrap();
    assert!(
        undone
            .steps
            .iter()
            .all(|step| step.state == StepState::Undone)
    );
    assert!(text("ports").starts_with("8080, see") && !bench.item("port-two").unwrap().archived);

    // 又来一次：只给它看上次以后的提交，更新记录不再给
    bench.tidy(|| ());
    let again = reviewed.locked()[1].clone();
    assert!(again.contains("Ship the titlebar") && !again.contains("Added the titlebar"));
}

/// 定时任务自己跑的不看、不算进没整理的；人在里面说的照看。自动的隔几天才通看，不看用户的要求。
#[test]
fn 定时任务的会话不算_自动的不碰用户的要求() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let job = |id: &str, more: &[&str]| {
        let (mut one, mut items) = talk(id, at, "Publish the nightly build");
        one.scheduled = true;
        items.extend(more.iter().flat_map(|said| talk(id, at, said).1));
        (one, items)
    };
    let fake = Fake {
        talks: vec![
            job("codex/1", &[]),
            job("codex/2", &["never publish on sundays"]),
        ],
        answers: Mutex::new(vec!["[]".into(); 2]),
        ..Fake::default()
    };
    let (asked, reviewed) = (fake.asked.clone(), fake.reviewed.clone());
    let bench = Bench::with(fake);
    let key = bench.open("none").key;
    bench.memory.count_talks();
    assert_eq!(bench.book().place.talks, 0);
    bench.save("fact", "Known");
    let ask = json!({ "name": "wish", "description": "Ask first", "type": "feedback",
        "text": "Ask first", "quote": "ask first" });
    assert!(!bench.tool("memory_save", ask).error);
    let find = || bench.memory.find(&key, "").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let auto = || {
        bench
            .memory
            .work_out(&find(), &Scope::New, true, &stop)
            .unwrap()
    };
    auto();
    let prompts = asked.locked().clone();
    let [prompt] = &prompts[..] else {
        panic!("{prompts:?}")
    };
    assert!(prompt.contains("on sundays") && !prompt.contains("nightly build"));
    assert_eq!(find().marks.len(), 2, "没有人说话的也记下看过了");
    let review = reviewed.locked().join("");
    assert!(review.contains("\"fact\":{") && !review.contains("\"wish\":{"));
    assert!(review.contains("- wish — Ask first"), "只告诉它有这一条");
    auto();
    assert_eq!(reviewed.locked().len(), 1, "隔几天才通看一次");
    bench.tidy(|| ());
    assert!(reviewed.locked()[1].contains("\"wish\":{"), "手动的都看");
}

/// 名称换过的（`v1.0-batch`），以前的版本没把别的各条里指着它的换掉。
#[test]
fn 指着旧名称的链接_导入时换掉_以前没换的补上() {
    let bench = Bench::new();
    let own = bench.own();
    std::fs::write(
        own.join("v1.0-batch.md"),
        file("Batch", "project", "see [[log_dir]]"),
    )
    .unwrap();
    std::fs::write(
        own.join("log_dir.md"),
        file("Logs", "project", "in [[v1.0-batch]] [[none.x]]"),
    )
    .unwrap();
    bench.open("copy");
    let text = |name: &str| {
        let one = bench.memory.find("", &bench.app()).unwrap();
        bench.memory.whole(&one).get(name).unwrap().text.clone()
    };
    assert_eq!(text("v1-0-batch"), "see [[log-dir]]");
    assert_eq!(text("log-dir"), "in [[v1-0-batch]] [[none.x]]");
    bench.save("log-dir", "in [[v1.0-batch]]");
    bench.memory.heal();
    assert_eq!(text("log-dir"), "in [[v1-0-batch]]");
}

/// 后一批看得到前一批写的，又改了同一条的并成一处：撤销回到原来的。
#[test]
fn 前后两批改了同一条_并成一处改动() {
    use super::tidy::tests::{Fake, long};
    let at = fr_core::store::now_ms();
    let edit = |text: &str| {
        json!([{ "op": "edit", "name": "release", "type": "project",
                 "description": "How to release the app", "text": text, "why": text }])
        .to_string()
    };
    let talks = (0..4).map(|n| {
        long(
            &format!("codex/{n}"),
            at - n * 1000,
            "how to release the app",
        )
    });
    let fake = Fake {
        talks: talks.collect(),
        answers: Mutex::new(vec![edit("first"), edit("second")]),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    let key = bench.open("none").key;
    let args = json!({ "name": "release", "description": "How to release the app", "type": "project", "text": "origin" });
    assert!(!bench.tool("memory_save", args).error);
    bench.tidy(|| ());
    assert!(asked.locked()[1].contains("first"), "第二批看到的是改过的");
    let one = bench.memory.find(&key, "").unwrap();
    let made = bench.memory.tidied(&one);
    let [step] = &made.steps[..] else {
        panic!("{made:?}")
    };
    let text = |note: &Option<Note>| note.as_ref().unwrap().text.clone();
    assert_eq!((&*text(&step.old), &*text(&step.new)), ("origin", "second"));
    assert!(step.why.contains("first") && step.why.contains("second"));
    bench.ask(method::UNDO, json!({ "key": key })).unwrap();
    assert_eq!(
        text(&bench.memory.whole(&one).get("release").cloned()),
        "origin"
    );
}

/// 停在半路的，也告诉借了会话的那台：看过的记下，没看的还在，它自己又能整理了。
#[test]
fn 别的主机的会话整理到一半_看过的才记下() {
    use super::tidy::tests::{Fake, long};
    let at = fr_core::store::now_ms();
    let far = (0..4).map(|n| long(&format!("claude/{n}"), at - n * 1000, "said"));
    let (mine, theirs) = (
        Fake {
            answers: Mutex::new(vec![adds("one")]),
            ..Fake::default()
        },
        Fake {
            talks: far.collect(),
            ..Fake::default()
        },
    );
    let (here, there) = (Bench::with(mine), Bench::on("m2", theirs));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    here.reaches(&there);
    there.tool("memory_index", json!({}));
    let place = here.tidy(|| ());
    assert!(place.halted && here.item("one").is_some());
    let one = there.memory.find("", &there.app()).unwrap();
    assert_eq!(
        one.marks.keys().collect::<Vec<_>>(),
        ["claude/2", "claude/3"]
    );
    assert_eq!(there.memory.fresh_talks(&one).len(), 2);
    assert!(!there.memory.tidying.lent(&one.id));
    // 一批都没成的：那台的什么都不记，也不再等
    let place = here.tidy(|| ());
    assert!(!place.halted && !place.trouble.is_empty());
    let after = there.memory.find("", &there.app()).unwrap();
    assert!(after.marks == one.marks && !there.memory.tidying.lent(&one.id));
}

/// 写 `名称.md`、大写的：认得是已有的那条，原来有的几样不丢。
#[test]
fn 名称写得不合规的认得是哪条() {
    let bench = Bench::new();
    bench.open("none");
    let args = json!({
        "name": "port", "description": "Port", "type": "feedback", "text": "3000",
        "quote": "use 3000", "only_here": true
    });
    bench.tool("memory_save", args);
    let rev = bench.item("port").unwrap().rev;
    let args = json!({
        "name": "Port.md", "description": "Port", "type": "feedback", "text": "4000", "rev": rev
    });
    let told = bench.tool("memory_save", args);
    assert!(!told.error, "{}", told.text);
    let item = bench.item("port").unwrap();
    assert!(item.only == "m1" && item.quote == "use 3000");
    let args = json!({ "name": "port.md", "rev": item.rev });
    assert!(!bench.tool("memory_archive", args).error);
}

/// 还没用过记忆的项目直接整理：整理到哪了要记住，出错的说得出来。
#[test]
fn 没用过的项目直接整理_记得整理到哪() {
    use super::tidy::tests::{Fake, talk};
    let at = fr_core::store::now_ms();
    let fake = Fake {
        talks: vec![talk("codex/1", at, "please run the tests first")],
        answers: Mutex::new(vec!["[]".into()]),
        ..Fake::default()
    };
    let asked = fake.asked.clone();
    let bench = Bench::with(fake);
    bench.open("none");
    let memory = &bench.memory;
    memory.kept.locked().apply(|kept| kept.projects.clear());
    let tidy = || {
        let ask = fr_core::memory::Tidy {
            dir: bench.app(),
            scope: Scope::New,
            ..Default::default()
        };
        memory.launch(ask, false, false).unwrap();
        while memory.tidying.run().is_some() {
            std::thread::sleep(Duration::from_millis(5));
        }
        memory.find("", &bench.app()).unwrap()
    };
    let one = tidy();
    assert!(one.tidied > 0 && one.marks.len() == 1 && one.trouble.is_empty());
    tidy();
    assert_eq!(asked.locked().len(), 1, "没有新的不再问");
}

#[test]
fn 预览版_4_存的换过来() {
    let home = std::env::temp_dir().join(format!("kuai-memory-old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let digest = |key: &str| fr_core::mcp::digest_of(key)[..12].to_string();
    let (web, old) = (digest("remote:x.test/me/web"), digest("local:m1:/srv/web"));
    std::fs::create_dir_all(home.join("memory").join(&old).join("notes")).unwrap();
    let note = home.join("memory").join(&old).join("notes/a.md");
    std::fs::write(note, file("A", "project", "Text")).unwrap();
    let kept = json!({ "projects": [
        { "id": old, "key": "remote:x.test/me/web", "was": ["local:m1:/srv/web"], "name": "web",
          "dir": "/srv/web", "on": true, "opened": true },
        { "id": digest("remote:x.test/me/api"), "key": "remote:x.test/me/api", "name": "api", "on": false },
    ] });
    let mut kept: Kept = serde_json::from_value(kept).unwrap();
    let spots = from_old(&mut kept, &home.join("memory"));
    assert!(kept.on && kept.range == Range::Picked);
    assert_eq!(kept.picked, Some(BTreeSet::from([web.clone()])));
    assert!(home.join("memory").join(&web).join("notes/a.md").exists());
    assert_eq!(
        (&*spots[0].id, &*spots[0].at, spots.len()),
        (&*web, "x.test/me/web", 1)
    );
    let text = serde_json::to_string(&kept).unwrap();
    assert!(!text.contains("remote:") && !text.contains("\"key\""));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn 对话里写了记忆的那一步_换成一行() {
    use fr_core::agent::{Body, EditOp, FileEdit, Hunk, Item, ItemStatus, ToolClass};
    let bench = Bench::new();
    let place = bench.open("none");
    let noted = |body: Body, status: ItemStatus| {
        let mut item = Item {
            id: "1".into(),
            turn: 1,
            at: 0,
            end: None,
            status,
            body,
        };
        bench.memory.noted(&mut item);
        match item.body {
            Body::Noted {
                name,
                about,
                project,
            } => Some((name, about, project)),
            _ => None,
        }
    };
    let some = |name: &str, about: &str| {
        let project = String::new();
        Some((name.to_string(), about.to_string(), project))
    };

    // 别家用工具写：名称照写成的那个
    let args = json!({
        "name": "build", "description": "Build with make", "type": "project", "text": "Run make.",
    });
    let told = bench.tool("memory_save", args.clone());
    let called = |name: &str, input: String, output: &str| Body::Tool {
        class: ToolClass::Other,
        name: name.into(),
        target: String::new(),
        detail: String::new(),
        input,
        output: output.into(),
        images: Vec::new(),
        sub: None,
    };
    let save = "mcp__kuai_memory__memory_save";
    let item = |output: &str| called(save, args.to_string(), output);
    assert_eq!(
        noted(item(&told.text), ItemStatus::Done),
        some("build", "Build with make")
    );
    assert_eq!(noted(item(&told.text), ItemStatus::Running), None);
    assert_eq!(noted(item("The note changed"), ItemStatus::Done), None);
    // 参数在外面多包了一层
    let wrapped = json!({ "arguments": args.to_string() }).to_string();
    assert_eq!(
        noted(called(save, wrapped, &told.text), ItemStatus::Done),
        some("build", "Build with make")
    );
    let other = called("mcp__notes__memory_save", args.to_string(), &told.text);
    assert_eq!(noted(other, ItemStatus::Done), None, "别的服务的");

    // Claude Code 往它那份目录里写
    let root = bench.home.join(".kuai/memory").join(&place.key);
    let wrote = |file: &str, lines: &[&str]| {
        let hunk = Hunk {
            lines: lines.iter().map(|line| line.to_string()).collect(),
            ..Hunk::default()
        };
        let path = root.join("claude").join(file);
        let edit = FileEdit::new(path.to_string_lossy(), EditOp::Add, vec![hunk]);
        let body = Body::Edit {
            files: vec![edit],
            output: String::new(),
        };
        noted(body, ItemStatus::Done)
    };
    let head = [
        "+---",
        "+name: deploy",
        "+description: \"Tag first\"",
        "+---",
    ];
    let some =
        |name: &str, about: &str| Some((name.to_string(), about.to_string(), place.key.clone()));
    assert_eq!(wrote("deploy.md", &head), some("deploy", "Tag first"));
    // 只改了正文的找正本；都没有的写名称
    assert_eq!(
        wrote("build.md", &["-Run make.", "+Run ninja."]),
        some("build", "Build with make")
    );
    assert_eq!(wrote("new.md", &["+x"]), some("new", "new"));
    // 照编号找得到。AI 这时 `cd` 在嵌着的仓库里的话，照目录找的是另一个项目，空的
    std::fs::create_dir_all(bench.home.join("app/docs/.git")).unwrap();
    let book = |ask: Value| -> Book {
        serde_json::from_value(bench.ask(method::BOOK, ask).unwrap()).unwrap()
    };
    assert_eq!(book(json!({ "key": place.key })).items.len(), 1);
    let docs = bench.home.join("app/docs").to_string_lossy().into_owned();
    let docs = book(json!({ "dir": docs }));
    assert!(docs.place.key != place.key && docs.items.is_empty());
    assert_eq!(wrote("MEMORY.md", &["+- [a](a.md)"]), None, "索引");
    assert_eq!(wrote("../notes/build.md", &["+x"]), None);
    // 删了的、在对话里搜到这句话的不算
    let path = root.join("claude/build.md");
    let gone = Body::Edit {
        files: vec![FileEdit::new(
            path.to_string_lossy(),
            EditOp::Delete,
            Vec::new(),
        )],
        output: String::new(),
    };
    assert_eq!(noted(gone, ItemStatus::Done), None);
    let mut search = called(save, args.to_string(), &told.text);
    if let Body::Tool { class, .. } = &mut search {
        *class = ToolClass::Search;
    }
    assert_eq!(noted(search, ItemStatus::Done), None);
}
