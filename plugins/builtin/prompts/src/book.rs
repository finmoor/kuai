//! 存着的提示词：增删改、按名称找。存在 kuaid 那里，各台主机共用（`host.share.*`）：只说改了的几格，别的主机刚改
//! 的不盖掉。原来存在数据目录的 `prompts.json`（另装的那份 JavaScript 插件也这样存），头一次读时搬过去。

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Host, Reply};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub text: String,
    /// 插入过几次
    #[serde(default, deserialize_with = "count")]
    pub used: u64,
    /// 不认得的照样留着
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

fn count<'de, D: Deserializer<'de>>(from: D) -> Result<u64, D::Error> {
    Ok(Value::deserialize(from)?.as_u64().unwrap_or(0))
}

/// 名称一样：不分大小写，两头的空白不算。
fn plain(name: &str) -> String {
    name.trim().to_lowercase()
}

/// 一条的各格，不带编号。
type Cells = Map<String, Value>;

/// 存提示词的地方：编号 → 各格。
pub trait Shelf {
    fn all(&self) -> Reply<BTreeMap<String, Cells>>;
    /// 换给的几格，null 是去掉。
    fn set(&self, id: &str, cells: Cells) -> Reply<()>;
    fn delete(&self, id: &str) -> Reply<()>;
}

impl Shelf for Host {
    fn all(&self) -> Reply<BTreeMap<String, Cells>> {
        self.shared()
    }

    fn set(&self, id: &str, cells: Cells) -> Reply<()> {
        self.share(id, cells)
    }

    fn delete(&self, id: &str) -> Reply<()> {
        self.unshare(id)
    }
}

impl Prompt {
    fn cells(&self) -> Cells {
        match serde_json::to_value(self) {
            Ok(Value::Object(mut cells)) => {
                cells.remove("id");
                cells
            }
            _ => Cells::new(),
        }
    }

    /// 缺名称、内容的不算。
    fn of(id: String, mut cells: Cells) -> Option<Prompt> {
        cells.insert("id".into(), id.into());
        let one = Prompt::deserialize(Value::Object(cells)).ok()?;
        (!one.name.is_empty() && !one.text.is_empty()).then_some(one)
    }
}

pub struct Book {
    items: Vec<Prompt>,
}

impl Book {
    /// 读出存着的。`dir` 里有原来那份的搬过去；`log` 写日志。
    pub fn open(shelf: &dyn Shelf, dir: &Path, log: &dyn Fn(&str)) -> Reply<Book> {
        let mut all = shelf.all()?;
        move_in(shelf, &mut all, &dir.join("prompts.json"), log)?;
        let items = all.into_iter();
        let items = items.filter_map(|(id, cells)| Prompt::of(id, cells));
        Ok(Book {
            items: items.collect(),
        })
    }

    /// 改了存下。存不了的退回原来的样子：报了错的不能过一会儿又冒出来。
    pub fn change(&mut self, shelf: &dyn Shelf, work: impl FnOnce(&mut Vec<Prompt>)) -> Reply<()> {
        let was = self.items.clone();
        work(&mut self.items);
        self.save(shelf, &was).inspect_err(|_| self.items = was)
    }

    fn save(&self, shelf: &dyn Shelf, was: &[Prompt]) -> Reply<()> {
        for one in &self.items {
            let old = was.iter().find(|old| old.id == one.id);
            let (mut cells, old) = (one.cells(), old.map(Prompt::cells).unwrap_or_default());
            cells.retain(|name, value| old.get(name) != Some(value));
            if !cells.is_empty() {
                shelf.set(&one.id, cells)?;
            }
        }
        for old in was {
            if self.find(&old.id).is_none() {
                shelf.delete(&old.id)?;
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn find(&self, id: &str) -> Option<&Prompt> {
        self.items.iter().find(|one| one.id == id)
    }

    /// 用得多的在前，一样多的照名称。
    pub fn sorted(&self) -> Vec<&Prompt> {
        let mut all: Vec<&Prompt> = self.items.iter().collect();
        all.sort_by_cached_key(|one| (std::cmp::Reverse(one.used), order(&one.name)));
        all
    }

    /// 别的提示词已经叫这个名称。`id` 是正在改的那一个，新加的是空的。
    pub fn taken(&self, name: &str, id: &str) -> bool {
        let name = plain(name);
        (self.items.iter()).any(|one| one.id != id && plain(&one.name) == name)
    }

    /// 输入框里打的 `query` 说的是哪几个：名称一样的只有它，不然是名称里有它的。
    pub fn matching(&self, query: &str) -> Vec<&Prompt> {
        let (all, query) = (self.sorted(), plain(query));
        let exact: Vec<_> = (all.iter().copied())
            .filter(|one| plain(&one.name) == query)
            .collect();
        match exact.is_empty() {
            true => (all.into_iter())
                .filter(|one| one.name.to_lowercase().contains(&query))
                .collect(),
            false => exact,
        }
    }
}

/// 改 `id` 那一个；没有的（新加的不带 `id`，或者正改着被删了）添一个。
pub fn put(items: &mut Vec<Prompt>, id: &str, name: &str, text: &str) {
    let (name, text) = (name.trim().to_string(), text.to_string());
    if let Some(was) = items.iter_mut().find(|one| one.id == id) {
        (was.name, was.text) = (name, text);
        return;
    }
    let id = (fr_core::store::now_ms()..)
        .map(|n| format!("p{n}"))
        .find(|id| !items.iter().any(|one| one.id == *id));
    items.push(Prompt {
        id: id.unwrap_or_default(),
        name,
        text,
        ..Prompt::default()
    });
}

/// 照名称排的先后：符号、数字、字母（不分大小写）、汉字。常用的汉字照拼音：GB 2312 的一级字就是照它排的。
fn order(name: &str) -> (Vec<(u8, u32)>, std::cmp::Reverse<String>) {
    let rank = |c: char| match (c, u32::from(c)) {
        ('0'..='9' | 'a'..='z', code) => (1, code),
        (_, code) if !c.is_alphanumeric() => (0, code),
        (_, code) => match encoding_rs::GBK.encode(c.encode_utf8(&mut [0; 4])).0[..] {
            [high @ 0xB0..=0xD7, low @ 0xA1..=0xFF] => (2, u32::from(high) << 8 | u32::from(low)),
            _ => (3, code),
        },
    };
    let ranks = name.to_lowercase().chars().map(rank).collect();
    // 只差大小写的，小写的在前
    (ranks, std::cmp::Reverse(name.to_string()))
}

/// 文件正被别的程序占着（杀毒、同步盘、备份）的，隔一会儿再试，最多约 1 秒。
fn patient<T>(mut work: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    // Windows 的「正被占用」「被锁住」
    let held = |err: &std::io::Error| {
        matches!(
            err.kind(),
            ErrorKind::PermissionDenied | ErrorKind::ResourceBusy
        ) || cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33))
    };
    for _ in 0..20 {
        match work() {
            Err(err) if held(&err) => std::thread::sleep(Duration::from_millis(50)),
            done => return done,
        }
    }
    work()
}

/// `prompts.json` 加上 `more`：`.new`、`.bak`、`.broken`。
fn beside(file: &Path, more: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(more);
    name.into()
}

/// 读出来；没有的是空的。内容坏了的（写到一半断电）改名成 `.broken` 留着，用上一份（`.bak`）。读不了的报错：
/// 当成没有的话，下次存就把原来的盖掉了。
fn load(file: &Path, log: &dyn Fn(&str)) -> Reply<Vec<Prompt>> {
    let shown = file.display();
    let failed = |err: std::io::Error| {
        RpcError::other(format!("无法读取 {shown}：{err}"))
            .en(format!("Cannot read {shown}: {err}"))
    };
    loop {
        let bytes = match patient(|| std::fs::read(file)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(failed(err)),
        };
        let why = match fr_plugin::rpc::parse(&bytes) {
            Ok(Value::Array(all)) => {
                let known =
                    |one: &Prompt| ![&one.id, &one.name, &one.text].contains(&&String::new());
                let all = all
                    .into_iter()
                    .filter_map(|one| Prompt::deserialize(one).ok());
                return Ok(all.filter(known).collect());
            }
            Ok(_) => "不是一个列表".to_string(),
            Err(why) => why.to_string(),
        };
        log(&format!("{shown} is corrupt, renamed to .broken: {why}"));
        patient(|| std::fs::rename(file, beside(file, ".broken"))).map_err(failed)?;
        // 上一份也坏了的，下一圈读出来再看；用过就没有了，不会一直转
        let backup = beside(file, ".bak");
        if backup.exists() {
            patient(|| std::fs::rename(&backup, file)).map_err(failed)?;
        }
    }
}

/// 原来存在 `file` 里的搬到共用的那份里，搬完改名留着。编号换成内容的散列：几台各自搬，一样的并成一条。
/// 已经有的不动；存不下的（太长）记进日志。
fn move_in(
    shelf: &dyn Shelf,
    all: &mut BTreeMap<String, Cells>,
    file: &Path,
    log: &dyn Fn(&str),
) -> Reply<()> {
    if !file.exists() {
        return Ok(());
    }
    for one in load(file, log)? {
        let whole = fr_core::repo::digest([one.name.as_bytes(), b"\n", one.text.as_bytes()]);
        let id = format!("f{whole}");
        if all.contains_key(&id) {
            continue;
        }
        match shelf.set(&id, one.cells()) {
            Ok(()) => drop(all.insert(id, one.cells())),
            Err(err) if err.code == RpcError::TOO_BIG => {
                log(&format!(
                    "Could not move prompt {}: {}",
                    one.name, err.message
                ));
            }
            Err(err) => return Err(err),
        }
    }
    let moved = beside(file, ".moved");
    if let Err(err) = patient(|| std::fs::rename(file, &moved)) {
        log(&format!("Could not rename {}: {err}", file.display()));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use std::cell::{Cell, RefCell};

    use serde_json::json;

    use super::*;

    /// 临时的数据目录，用完删掉。
    pub struct Dir(pub PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Dir {
            let id = std::process::id();
            let dir = std::env::temp_dir().join(format!("kuai-prompts-{id}-{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            Dir(dir)
        }

        pub fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
        }

        pub fn write(&self, name: &str, text: &str) {
            std::fs::create_dir_all(&self.0).unwrap();
            std::fs::write(self.0.join(name), text).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 替 kuaid 存着的；`full` 时存不下。
    #[derive(Default)]
    struct Kept {
        all: RefCell<BTreeMap<String, Cells>>,
        full: Cell<bool>,
    }

    impl Shelf for Kept {
        fn all(&self) -> Reply<BTreeMap<String, Cells>> {
            Ok(self.all.borrow().clone())
        }

        fn set(&self, id: &str, cells: Cells) -> Reply<()> {
            if self.full.get() {
                return Err(RpcError::new(RpcError::TOO_BIG, "满了"));
            }
            let mut all = self.all.borrow_mut();
            all.entry(id.to_string()).or_default().extend(cells);
            Ok(())
        }

        fn delete(&self, id: &str) -> Reply<()> {
            self.all.borrow_mut().remove(id);
            Ok(())
        }
    }

    impl Kept {
        fn open(&self, dir: &Dir) -> Book {
            Book::open(self, &dir.0, &|_| {}).unwrap()
        }

        fn json(&self) -> Value {
            json!(*self.all.borrow())
        }
    }

    fn names(found: Vec<&Prompt>) -> Vec<&str> {
        found.into_iter().map(|one| one.name.as_str()).collect()
    }

    #[test]
    fn 按名称找_一样的只有它_不然是有它的_用得多的在前() {
        let (kept, dir) = (Kept::default(), Dir::new("find"));
        let mut all = kept.open(&dir);
        let change = |all: &mut Book, work: &dyn Fn(&mut Vec<Prompt>)| {
            all.change(&kept, work).unwrap();
        };
        change(&mut all, &|items| put(items, "", "审查", "a"));
        change(&mut all, &|items| put(items, "", " 审查安全 ", "b"));
        change(&mut all, &|items| put(items, "", "Commit", "c"));
        change(&mut all, &|items| items[1].used = 3);
        assert_eq!(names(all.matching("审查")), ["审查"]);
        assert_eq!(names(all.matching("审")), ["审查安全", "审查"]);
        assert_eq!(names(all.matching(" commit")), ["Commit"]);
        assert_eq!(names(all.matching("没有")), [""; 0]);
        let id = all.items[2].id.clone();
        assert!(all.taken("COMMIT", "") && !all.taken("commit", &id));
        let first = all.items[0].id.clone();
        change(&mut all, &|items| put(items, &first, "看代码", "d"));
        assert_eq!(all.items.len(), 3);
        assert_eq!(all.find(&first).unwrap().text, "d");
    }

    #[test]
    fn 一样多的照名称排_字母不分大小写_汉字照拼音() {
        let (kept, dir) = (Kept::default(), Dir::new("sort"));
        let given = [
            "重构",
            "b",
            "B",
            "写测试",
            "10",
            "_x",
            "审查",
            "a",
            "安全",
            "Ab",
            "「引用」",
        ];
        let add = |items: &mut Vec<Prompt>| {
            for name in given {
                put(items, "", name, "x");
            }
        };
        let mut all = kept.open(&dir);
        all.change(&kept, add).unwrap();
        let wanted = [
            "_x",
            "「引用」",
            "10",
            "a",
            "Ab",
            "b",
            "B",
            "安全",
            "审查",
            "写测试",
            "重构",
        ];
        assert_eq!(names(all.sorted()), wanted);
    }

    #[test]
    fn 只说改了的几格_存不了的退回原样() {
        let (kept, dir) = (Kept::default(), Dir::new("cells"));
        let one = json!({ "name": "审查", "text": "a", "used": 2, "color": "red" });
        let half = json!({ "used": 1 });
        *kept.all.borrow_mut() = serde_json::from_value(json!({ "1": one, "half": half })).unwrap();
        let mut all = kept.open(&dir);
        assert_eq!(names(all.sorted()), ["审查"]);
        // 别的主机刚改的内容，这里只加次数，不盖掉
        kept.set("1", Cells::from_iter([("text".into(), json!("b"))]))
            .unwrap();
        all.change(&kept, |items| items[0].used += 1).unwrap();
        let now = json!({ "name": "审查", "text": "b", "used": 3, "color": "red" });
        assert_eq!(kept.json(), json!({ "1": now, "half": half }));

        kept.full.set(true);
        let failed = all.change(&kept, |items| put(items, "", "新的", "x"));
        assert!(failed.is_err() && names(all.sorted()) == ["审查"]);
        all.change(&kept, |items| items.clear()).unwrap();
        assert_eq!(kept.json(), json!({ "half": half }));
    }

    #[test]
    fn 原来存的搬过去_两台一样的并成一条_坏了的用上一份() {
        let (kept, dir) = (Kept::default(), Dir::new("move"));
        let old = r#"[null,{"id":"1","name":"a","text":"b","used":null,"color":"red"},{"id":"","name":"c","text":"d"}]"#;
        dir.write("prompts.json", old);
        let all = kept.open(&dir);
        assert_eq!(names(all.sorted()), ["a"]);
        assert_eq!(
            (all.items[0].used, &all.items[0].rest["color"]),
            (0, &json!("red"))
        );
        assert_eq!(dir.read("prompts.json.moved"), old);
        // 再开不搬了；另一台一样的那条，编号也一样
        let other = Dir::new("move-2");
        other.write(
            "prompts.json.bak",
            r#"[{"id":"9","name":"a","text":"b","used":4}]"#,
        );
        other.write("prompts.json", "[{");
        kept.open(&dir);
        let all = kept.open(&other);
        assert_eq!((all.items.len(), all.items[0].used), (1, 0));
        assert_eq!(other.read("prompts.json.broken"), "[{");

        // 半个表情（JavaScript 存的）不算坏；两份都坏了的从头来
        let third = Dir::new("move-3");
        third.write(
            "prompts.json",
            r#"[{"id":"1","name":"z\ud83d","text":"b"}]"#,
        );
        assert_eq!(names(kept.open(&third).sorted()), ["a", "z\u{fffd}"]);
        third.write("prompts.json", "{}");
        third.write("prompts.json.bak", "x");
        assert_eq!(kept.open(&third).items.len(), 2);

        // 太长的存不下：留在改了名的那份里
        kept.full.set(true);
        third.write("prompts.json", r#"[{"id":"1","name":"new","text":"b"}]"#);
        assert_eq!(kept.open(&third).items.len(), 2);
        assert!(third.read("prompts.json.moved").contains("new"));
    }
}
