use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

struct Bench {
    memory: Memory,
    home: PathBuf,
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
        static NTH: AtomicUsize = AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("kuai-memory-{}-{nth}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("app/.git")).unwrap();
        let (repo, config) = (home.join("app"), home.join("claude"));
        let around = Around {
            machine: "m1".into(),
            repos: Box::new(move || vec![repo.to_string_lossy().into_owned()]),
            claude: Box::new(move || vec![config.clone()]),
            changed: Box::new(|| {}),
            talks: Box::new(talks),
            pending: Box::new(Vec::new),
        };
        let memory = Memory::load(&home.join(".kuai"), around);
        Bench { memory, home }
    }

    fn app(&self) -> String {
        self.home.join("app").to_string_lossy().into_owned()
    }

    fn ask(&self, method: &str, params: Value) -> Result<Value> {
        self.memory.request(method, params, None)
    }

    fn open(&self, take: &str) -> Place {
        let ask = json!({ "dir": self.app(), "on": true, "take": take });
        let shelf = self.ask(method::SWITCH, ask).unwrap();
        serde_json::from_value::<Shelf>(shelf)
            .unwrap()
            .projects
            .remove(0)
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
    let off = json!({ "dir": bench.app(), "on": false });
    bench.ask(method::SWITCH, off).unwrap();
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
    let off = json!({ "key": key, "on": false });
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
    bench
        .ask(method::SWITCH, json!({ "dir": bench.app(), "on": false }))
        .unwrap();
    std::fs::write(own.join("d.md"), file("About d", "project", "Text d")).unwrap();
    let place = bench.open("none");
    assert_eq!((place.again, place.fresh), (true, 2));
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
fn 同步_没开的也收也报_只在本机的不报() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{Fields, Step};
    let remote = |bench: &Bench| {
        let config = "[remote \"origin\"]\n\turl = https://x.com/a/b.git\n";
        std::fs::write(bench.home.join("app/.git/config"), config).unwrap();
    };
    let (here, there) = (Bench::new(), Bench::new());
    here.open("none");
    let args = json!({ "name": "one", "description": "One", "type": "project", "text": "First" });
    here.tool("memory_save", args);
    assert!(
        here.memory.read_sync().unwrap().items.is_empty(),
        "没有远端的不同步"
    );
    // 后来加了远端：接着用原来的
    remote(&here);
    assert_eq!(here.book().items.len(), 1);
    let items = here.memory.read_sync().unwrap().items;
    assert_eq!(items.len(), 1);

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
            fresh: false,
            folded: &|_| None,
            foreign: true,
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
    // 那台开了：同步来的就在里面，也给了 Claude Code
    remote(&there);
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
    assert_eq!(put(Some(second), None).ok().unwrap(), None);
    assert!(there.item("one").is_none() && !dir.join("one.md").exists());
}
