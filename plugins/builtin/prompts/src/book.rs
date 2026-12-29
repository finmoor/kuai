//! 存着的提示词：增删改、按名称找，存在数据目录的 `prompts.json`（另装的那份 JavaScript 插件也是这样写的）。

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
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

pub struct Book {
    file: PathBuf,
    items: Vec<Prompt>,
}

impl Book {
    /// 读出目录 `dir` 里存着的；没有的是空的。`log` 写日志。
    pub fn open(dir: &Path, log: &dyn Fn(&str)) -> Reply<Book> {
        let file = dir.join("prompts.json");
        let items = load(&file, log)?;
        Ok(Book { file, items })
    }

    /// 改了存下。存不了的退回原来的样子：报了错的不能过一会儿又冒出来。
    pub fn change(&mut self, log: &dyn Fn(&str), work: impl FnOnce(&mut Vec<Prompt>)) -> Reply<()> {
        let was = self.items.clone();
        work(&mut self.items);
        save(&self.file, &self.items, log).inspect_err(|_| self.items = was)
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

/// 存下，上一份留成 `.bak`。先写到旁边再换上去：写到一半被结束，原来的还在。
fn save(file: &Path, items: &[Prompt], log: &dyn Fn(&str)) -> Reply<()> {
    let (new, backup) = (beside(file, ".new"), beside(file, ".bak"));
    let write = || {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(&new)?;
        out.write_all(&serde_json::to_vec(items)?)?;
        // 真写到盘上了再换：不然断电以后可能只剩个空文件
        out.sync_all()
    };
    let replace = || {
        file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        patient(write)?;
        match patient(|| std::fs::copy(file, &backup)) {
            // 头一次存还没有上一份；别的只是少留一份，照样存
            Err(err) if err.kind() != ErrorKind::NotFound => {
                log(&format!("Could not write {}: {err}", backup.display()));
            }
            _ => {}
        }
        patient(|| std::fs::rename(&new, file))
    };
    replace().map_err(|err| {
        let file = file.display();
        RpcError::other(format!("无法写入 {file}：{err}")).en(format!("Cannot write {file}: {err}"))
    })
}

#[cfg(test)]
pub mod tests {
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

        fn write(&self, name: &str, text: &str) {
            std::fs::create_dir_all(&self.0).unwrap();
            std::fs::write(self.0.join(name), text).unwrap();
        }

        fn open(&self) -> Book {
            Book::open(&self.0, &|_| {}).unwrap()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(found: Vec<&Prompt>) -> Vec<&str> {
        found.into_iter().map(|one| one.name.as_str()).collect()
    }

    #[test]
    fn 按名称找_一样的只有它_不然是有它的_用得多的在前() {
        let dir = Dir::new("find");
        dir.write(
            "prompts.json",
            r#"[null,{"id":"1","name":"审查","text":"a","used":0}]"#,
        );
        let mut all = dir.open();
        let change = |all: &mut Book, work: &dyn Fn(&mut Vec<Prompt>)| {
            all.change(&|_| {}, work).unwrap();
        };
        change(&mut all, &|items| put(items, "", " 审查安全 ", "b"));
        change(&mut all, &|items| put(items, "", "Commit", "c"));
        change(&mut all, &|items| items[1].used = 3);
        assert_eq!(names(all.matching("审查")), ["审查"]);
        assert_eq!(names(all.matching("审")), ["审查安全", "审查"]);
        assert_eq!(names(all.matching(" commit")), ["Commit"]);
        assert_eq!(names(all.matching("没有")), [""; 0]);
        let id = all.items[2].id.clone();
        assert!(all.taken("COMMIT", "") && !all.taken("commit", &id));
        change(&mut all, &|items| put(items, "1", "看代码", "d"));
        assert_eq!(all.items.len(), 3);
        assert_eq!(all.find("1").unwrap().text, "d");
    }

    #[test]
    fn 一样多的照名称排_字母不分大小写_汉字照拼音() {
        let dir = Dir::new("sort");
        let mut all = dir.open();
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
        all.change(&|_| {}, add).unwrap();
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
    fn 存成的样子和原来的插件一样_不认得的留着() {
        let dir = Dir::new("same");
        let kept = r#"[{"id":"1","name":"审查","text":"a\n{{b}}","used":2,"color":"red"}]"#;
        dir.write("prompts.json", kept);
        let mut all = dir.open();
        all.change(&|_| {}, |_| {}).unwrap();
        assert_eq!(dir.read("prompts.json"), kept);
        // 上一份留着
        all.change(&|_| {}, |items| items.clear()).unwrap();
        assert_eq!(
            (
                dir.read("prompts.json").as_str(),
                dir.read("prompts.json.bak")
            ),
            ("[]", kept.into())
        );
        // 次数没写、写坏了的从头数
        dir.write("prompts.json", r#"[{"id":"1","name":"a","text":"b","used":null},{"id":"2","name":"b","text":"c"},{"id":"","name":"c","text":"d"}]"#);
        let all = dir.open();
        assert_eq!(
            all.items.iter().map(|one| one.used).collect::<Vec<_>>(),
            [0, 0]
        );
    }

    #[test]
    fn 坏了的改名留着_用上一份_存不了的退回原样() {
        let dir = Dir::new("broken");
        let good = r#"[{"id":"1","name":"a","text":"b","used":0}]"#;
        dir.write("prompts.json", "[{");
        dir.write("prompts.json.bak", good);
        let mut all = dir.open();
        assert_eq!(names(all.sorted()), ["a"]);
        assert_eq!(
            (dir.read("prompts.json.broken"), dir.read("prompts.json")),
            ("[{".into(), good.into())
        );
        // 半个表情（JavaScript 存的）不算坏
        dir.write(
            "prompts.json",
            r#"[{"id":"1","name":"a\ud83d","text":"b"}]"#,
        );
        assert_eq!(names(dir.open().sorted()), ["a\u{fffd}"]);
        // 两份都坏了的从头来
        dir.write("prompts.json", "{}");
        dir.write("prompts.json.bak", "x");
        assert!(dir.open().is_empty());

        // `.new` 的位置上是个目录：写不进去
        std::fs::create_dir(dir.0.join("prompts.json.new")).unwrap();
        let err = all.change(&|_| {}, |items| items.clear()).unwrap_err();
        assert!(err.message.starts_with("无法写入 "), "{}", err.message);
        assert_eq!(names(all.sorted()), ["a"]);
    }
}
