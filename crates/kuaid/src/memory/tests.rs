use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

/// 别的主机报的项目。
type Others = Arc<Mutex<Vec<(String, Spot)>>>;

struct Bench {
    memory: Arc<Memory>,
    home: PathBuf,
    others: Others,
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
        let others = Others::default();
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
            claude: Box::new(move || vec![config.clone(), config.join("..").join("claude")]),
            changed: Box::new(|| {}),
            talks: Box::new(talks),
            pending: Box::new(Vec::new),
        };
        let memory = Arc::new(Memory::load(&home.join(".kuai"), around));
        let _ = cell.set(Arc::downgrade(&memory));
        Bench {
            memory,
            home,
            others,
        }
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
            assert!(self.memory.put_sync(&swap).is_ok(), "{key}");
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
    assert!(!bench.memory.carries(&bench.app()) && bench.tool("memory_index", json!({})).error);
    let place = bench.open("none");
    assert!(place.on && place.alone && bench.memory.any());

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
    assert!(index.contains("[build](build.md)") && index.contains("memory_save"));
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
    assert!(read("one.md").contains("First") && read("MEMORY.md").contains("[one](one.md)"));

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
    let count = bench.book().items.len();
    bench.align();
    assert_eq!(bench.book().items.len(), count, "再对齐一次不多不少");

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
    std::fs::write(dir.join("new.md"), file("New", "project", "Text")).unwrap();
    assert!(!bench.memory.align(&one, false).unwrap() && bench.item("new").is_none());
    let file = std::fs::File::options()
        .write(true)
        .open(dir.join("new.md"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    drop(file);
    assert!(bench.memory.align(&one, false).unwrap() && bench.item("new").is_some());
    assert!(!bench.memory.align(&one, false).unwrap());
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
    let stop = std::sync::atomic::AtomicBool::new(false);
    let work = |auto: bool| bench.memory.work_out(&find(), &Scope::New, auto, &stop);
    work(false).unwrap();
    assert!(asked.locked().len() == 2 && asked.locked()[0].contains("please run the tests first"));
    assert_eq!(bench.item("tests").unwrap().quote, "run the tests first");
    assert!(bench.item("old").unwrap().archived && find().tidied > 0);
    // 整理过的会话不再看
    work(false).unwrap();
    assert_eq!(asked.locked().len(), 2, "没有新的不问");
    let undo = |steps: Vec<usize>, accept: bool| {
        let ask = json!({ "key": key, "steps": steps, "accept": accept });
        serde_json::from_value::<Tidied>(bench.ask(method::UNDO, ask).unwrap()).unwrap()
    };
    let undone = undo(Vec::new(), false).steps;
    assert!(undone.iter().all(|step| step.state == StepState::Undone) && undone.len() == 2);

    // 模型答不对：不写，也不算整理过
    let mut one = find();
    (one.marks, one.tidied) = (BTreeMap::new(), 0);
    bench.memory.keep(&one).unwrap();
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
    let one = bench.memory.find(&key, "").unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    // 自动的：用户的要求只建议
    bench
        .memory
        .work_out(&one, &Scope::New, true, &stop)
        .unwrap();
    assert!(bench.item("tests").is_none() && bench.item("facts").is_some());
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
    assert_eq!(undo(Vec::new(), false), [Undone, Moved, Undone]);
    assert!(bench.item("tests").is_none() && bench.item("facts").is_some());
    assert!(!bench.item("old").unwrap().archived);
}

#[test]
fn 同步_没在用的也收也报_只在本机的不报() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{Fields, Step};
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    let id = here.open("none").key;
    here.save("one", "First");
    assert!(
        here.memory.read_sync().unwrap().items.is_empty(),
        "没有远端的不同步"
    );
    // 后来加了远端：编号不变，开始同步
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
    assert!(bench.memory.carries(&api) && bench.memory.carries(&bench.app()));
    let set = |ask: Value| -> Shelf {
        serde_json::from_value(bench.ask(method::SWITCH, ask).unwrap()).unwrap()
    };
    let shelf = set(json!({ "dir": api, "used": false }));
    assert_eq!((shelf.skip.len(), shelf.picked.len()), (1, 0));
    assert!(!bench.memory.carries(&api) && bench.memory.carries(&bench.app()));
    // 头一次选「仅所选项目」：带上有内容的
    let shelf = set(json!({ "range": "picked" }));
    assert_eq!(shelf.picked, [bench.book().place.key]);
    assert!(!bench.memory.carries(&api) && bench.memory.carries(&bench.app()));
    let shelf = set(json!({ "dir": api, "used": true }));
    assert_eq!(shelf.picked.len(), 2);
    set(json!({ "list": [] }));
    assert!(!bench.memory.carries(&bench.app()) && bench.memory.any());
    assert_eq!(bench.book().items.len(), 1, "内容还在");
    // 换回来，排除的还是原来那个
    let shelf = set(json!({ "range": "all" }));
    assert_eq!(shelf.skip.len(), 1);
    assert!(!bench.memory.carries(&api) && bench.memory.carries(&bench.app()));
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
    let with = || here.book().place.with;
    assert_eq!(with(), ["host-m2 上的 app"]);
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
    assert!(here.book().place.with.is_empty(), "同一个仓库的不用说");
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
    assert!(there.memory.carries(&there.app()));
}

#[test]
fn 仅此主机的不同步_别的主机写的说一声() {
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

    let change = |act: &str| {
        let ask = json!({ "key": here.book().place.key, "names": ["tool"], "act": act });
        here.ask(method::CHANGE, ask).unwrap();
    };
    change("here");
    let item = here.item("tool").unwrap();
    assert!(item.only_here && item.sync.is_empty());
    assert_eq!(here.memory.read_sync().unwrap().items.len(), 1);
    change("everywhere");
    assert_eq!(here.memory.read_sync().unwrap().items.len(), 2);
    // AI 存的时候就能说
    let args = json!({
        "name": "port", "description": "Port", "type": "project", "text": "3000", "only_here": true
    });
    here.tool("memory_save", args);
    assert!(here.item("port").unwrap().only_here);
}

/// 别的主机上有同名的：两条都在；那边删了它的，不带走只在这台的。
#[test]
fn 仅此主机的和别处同名_让开名称() {
    let (here, there) = (Bench::new(), Bench::on("m2", Default::default()));
    for bench in [&here, &there] {
        bench.remote("https://x.test/me/web");
        bench.open("none");
    }
    let args = json!({
        "name": "port", "description": "Port", "type": "project", "text": "3000", "only_here": true
    });
    here.tool("memory_save", args);
    there.save("port", "8080");
    here.takes(&there);
    let text = |name: &str| here.tool("memory_read", json!({ "name": name })).text;
    assert!(text("port").contains("8080"), "{}", text("port"));
    assert!(text("port-2").contains("3000"));
    assert!(here.item("port-2").unwrap().only_here);
    assert_eq!(here.memory.read_sync().unwrap().items.len(), 1);
    // 那边删了
    let ask = json!({ "key": there.book().place.key, "names": ["port"], "act": "remove" });
    there.ask(method::CHANGE, ask).unwrap();
    here.takes(&there);
    assert!(here.item("port").is_none() && here.item("port-2").is_some());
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
    assert!(item.only_here && item.quote == "use 3000");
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
