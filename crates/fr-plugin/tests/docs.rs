//! 开发文档（`plugins/README.md`、`plugins/docs/`）和代码对得上：
//!
//! - ` ```json ` 里是一条条完整的消息：照各个方法的类型读得进去，没有类型里没有的键；kuaid 发的和它真写
//!   出来的一样。` ```json <类型名> ` 里是消息里的一段
//! - ` ```toml ` 里是清单或清单里的一段：装得上，没有写错的键
//! - 方法、功能点、字段、条目的种类都写到了；每篇照一个样子；指到的文件都在；每个外挂插件都有一篇说它

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fr_core::plugins::Target;
use fr_core::preview::Preview;
use fr_core::view::Item;
use fr_plugin::manifest::{Group, Manifest};
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::shape::{self, Method, Shape};
use serde_json::Value;

/// 照类型读得进去，没有多出来的键。
fn read(shape: &Shape, value: &Value) -> Result<(), String> {
    match shape.unread(value)?.join("、") {
        extra if extra.is_empty() => Ok(()),
        extra => Err(format!("类型里没有：{extra}")),
    }
}

/// 另外和代码写出来的一样：kuaid 发出去的就是这个样子。
fn exact(shape: &Shape, value: &Value) -> Result<(), String> {
    read(shape, value)?;
    match shape.written(value)? {
        sent if sent == *value => Ok(()),
        sent => Err(format!("kuaid 发的是 {sent}")),
    }
}

/// ` ```json <类型名> ` 里写的一段。
const PIECES: &[(&str, Shape)] = &[
    ("RecItem", Shape::of::<RecItem>()),
    ("AskView", Shape::of::<AskView>()),
    ("View", Shape::of::<fr_plugin::proto::View>()),
    ("Panel", Shape::of::<Panel>()),
    ("Preview", Shape::of::<Preview>()),
    ("Block", Shape::BLOCK),
    ("Item", Shape::of::<Item>()),
    ("Target", Shape::of::<Target>()),
];

/// 方法，和它的参数、回答哪一头是 kuaid 写的。
fn method(name: &str) -> Option<(&'static Method, bool)> {
    (shape::from_kuaid(name).map(|one| (one, true)))
        .or_else(|| shape::from_plugin(name).map(|one| (one, false)))
}

// ---------- 读文档 ----------

fn plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn text_of(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    text.replace("\r\n", "\n")
}

/// 一篇文档：名字（`session`；总览是 `README`）和全文。
struct Page {
    name: String,
    file: PathBuf,
    text: String,
}

/// 文档里的一块代码：从第几行起、` ``` ` 后面写的、里面的字。
struct Block {
    line: usize,
    info: String,
    text: String,
}

fn page(file: PathBuf) -> Page {
    Page {
        name: file.file_stem().unwrap().to_string_lossy().into_owned(),
        text: text_of(&file),
        file,
    }
}

/// 各个功能点的那几篇。
fn docs() -> Vec<Page> {
    let mut pages: Vec<Page> = (std::fs::read_dir(plugins().join("docs")).unwrap())
        .map(|entry| page(entry.unwrap().path()))
        .collect();
    pages.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(!pages.is_empty());
    pages
}

fn all() -> Vec<Page> {
    let mut pages = docs();
    pages.push(page(plugins().join("README.md")));
    pages
}

impl Page {
    fn blocks(&self) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut open: Option<Block> = None;
        for (index, line) in self.text.lines().enumerate() {
            match (line.strip_prefix("```"), &mut open) {
                (Some(info), None) => {
                    open = Some(Block {
                        line: index + 1,
                        info: info.trim().to_string(),
                        text: String::new(),
                    });
                }
                (Some(_), Some(_)) => blocks.extend(open.take()),
                (None, Some(block)) => {
                    block.text.push_str(line);
                    block.text.push('\n');
                }
                (None, None) => {}
            }
        }
        assert!(open.is_none(), "{} 有一块代码没收尾", self.name);
        blocks
    }

    fn at(&self, block: &Block) -> String {
        format!("{}.md 第 {} 行", self.name, block.line)
    }
}

// ---------- 核对 ----------

#[test]
fn 例子照类型读得进去_kuaid_发的和它真发的一样() {
    let mut asked = BTreeSet::new();
    let mut answered = BTreeSet::new();
    for page in all() {
        for block in page.blocks() {
            let Some(piece) = block.info.strip_prefix("json") else {
                continue;
            };
            let at = page.at(&block);
            let values: Vec<Value> = serde_json::Deserializer::from_str(&block.text)
                .into_iter()
                .collect::<Result<_, _>>()
                .unwrap_or_else(|err| panic!("{at}：不是 JSON：{err}"));
            assert!(!values.is_empty(), "{at}：空的");
            if !piece.trim().is_empty() {
                let (_, shape) = (PIECES.iter().find(|(name, _)| *name == piece.trim()))
                    .unwrap_or_else(|| panic!("{at}：没有这个类型：{piece}"));
                for value in &values {
                    read(shape, value).unwrap_or_else(|err| panic!("{at}：{err}\n{value}"));
                }
                continue;
            }
            // 这一块里问了还没答的：编号 → 方法
            let mut open: BTreeMap<u64, (&Method, bool)> = BTreeMap::new();
            for value in &values {
                let wrong = |err: String| -> ! { panic!("{at}：{err}\n{value}") };
                if value["jsonrpc"] != "2.0" {
                    wrong("不是一条完整的消息".to_string());
                }
                let id = value["id"].as_u64();
                if let Some(name) = value["method"].as_str() {
                    let Some(known) = method(name) else {
                        wrong(format!("没有这个方法：{name}"))
                    };
                    let (one, ours) = known;
                    let check = if ours { exact } else { read };
                    check(&one.params, &value["params"]).unwrap_or_else(|err| wrong(err));
                    asked.insert(one.name);
                    match (id, one.answer) {
                        (Some(id), Some(_)) => drop(open.insert(id, known)),
                        (None, None) => {}
                        (Some(_), None) => wrong("通知不带 id".to_string()),
                        (None, Some(_)) => wrong("请求要带 id".to_string()),
                    }
                    continue;
                }
                let Some(known) = id.and_then(|id| open.remove(&id)) else {
                    wrong("不知道是答哪一句".to_string())
                };
                if let Some(error) = value.get("error") {
                    let error: RpcError = serde_json::from_value(error.clone())
                        .unwrap_or_else(|err| wrong(err.to_string()));
                    assert!(!error.message.is_empty(), "{at}：出错要写原因");
                    continue;
                }
                let (one, ours) = known;
                let check = if ours { read } else { exact };
                check(&one.answer.unwrap(), &value["result"]).unwrap_or_else(|err| wrong(err));
                answered.insert(one.name);
            }
            assert!(
                open.is_empty(),
                "{at}：问了没答：{:?}",
                open.values().map(|one| one.0.name).collect::<Vec<_>>()
            );
        }
    }
    for Method { name, answer, .. } in shape::FROM_KUAID.iter().chain(shape::FROM_PLUGIN) {
        assert!(asked.contains(name), "文档里没有 {name} 的例子");
        assert!(
            answer.is_none() || answered.contains(name),
            "文档里没有 {name} 的回答"
        );
    }
}

/// 上面的表里没漏方法：和插件架子的分派表比。
#[test]
fn 方法都在表里() {
    let source = text_of(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/serve.rs"));
    let mut found = 0;
    for line in source.lines().take_while(|line| *line != "mod tests {") {
        let name = (line.trim().strip_prefix('"')).and_then(|rest| rest.split_once("\" =>"));
        if let Some((name, _)) = name {
            assert!(shape::from_kuaid(name).is_some(), "{name}");
            found += 1;
        }
    }
    // 表里另有 initialize：架子自己答
    assert_eq!(found + 1, shape::FROM_KUAID.len());
}

#[test]
fn 清单的例子装得上_没有写错的键() {
    const HEAD: &str = "protocol = 4\nname = \"example\"\nversion = \"0.1.0\"\n";
    let mut found = 0;
    for page in all() {
        for block in page.blocks().iter().filter(|one| one.info == "toml") {
            let at = page.at(block);
            let text = match block.text.contains("protocol =") {
                true => block.text.clone(),
                false => format!("{HEAD}{}", block.text),
            };
            Manifest::parse(&text).unwrap_or_else(|err| panic!("{at}：{err}"));
            assert_eq!(Manifest::unread(&text), Vec::<String>::new(), "{at}");
            found += 1;
        }
    }
    assert!(found > 0);
}

/// 配图的索引照写的读得进去，没有写错的键。
#[test]
fn 配图的例子读得进去() {
    use fr_plugin::shots::{INDEX, Index};
    let page = docs().into_iter().find(|page| page.name == "shots");
    let blocks = page.unwrap().blocks();
    let info = format!("toml {INDEX}");
    let example = blocks.iter().find(|one| one.info == info).unwrap();
    assert_eq!(Index::unread(&example.text), Vec::<String>::new());
    let mut wrong = Vec::new();
    let shots = Index::parse(&example.text)
        .unwrap()
        .listed(|file| Some(file.to_string()), &mut wrong);
    assert_eq!((shots.len(), wrong), (2, Vec::new()));
    assert!(shots[0].en.is_some() && !shots[1].text_en.is_empty());
}

/// 不是讲一个功能点的几篇：消息的收发、配图。
const APART: [&str; 2] = ["protocol", "shots"];

/// 每篇一个样子：能做什么、清单、消息、时限和出错、调试、哪个外挂插件。
#[test]
fn 各篇照模板写_功能点_插件都写到了() {
    let pages = docs();
    for page in pages.iter().filter(|page| !APART.contains(&&*page.name)) {
        let mut heads = page
            .text
            .lines()
            .filter_map(|line| line.strip_prefix("## "));
        for want in ["清单", "消息", "时限和出错", "调试"] {
            assert!(
                heads.any(|head| head == want),
                "{}.md 没有「{want}」",
                page.name
            );
        }
        assert!(page.text.starts_with("# "), "{}.md 没有标题", page.name);
        assert!(
            page.text.lines().any(|line| line.starts_with("外挂插件：")),
            "{}.md 没写是哪个外挂插件",
            page.name
        );
    }

    // 组里的功能点写在那个组的那一篇里
    for group in Group::ALL {
        let page = pages.iter().find(|page| page.name == group.id());
        let text = &page
            .unwrap_or_else(|| panic!("没有 {}.md", group.id()))
            .text;
        for feature in group.features() {
            assert!(text.contains(&format!("`{feature}`")), "没写 {feature}");
        }
    }

    // 命令能放的几处，各有一行
    let command = pages.iter().find(|page| page.name == "command").unwrap();
    for place in fr_core::offers::WHERES {
        let row = format!("\n| `{place}` | ");
        assert!(command.text.matches(&row).count() >= 2, "{place}");
    }

    // 总览里列着每一篇、每个插件；每个官方插件有一篇说它
    let readme = text_of(&plugins().join("README.md"));
    for page in &pages {
        assert!(
            readme.contains(&format!("(docs/{}.md)", page.name)),
            "{}",
            page.name
        );
    }
    let official = plugins().join("official/plugins");
    let listed = std::fs::read_dir(&official)
        .unwrap_or_else(|_| panic!("没有 {official:?}：git submodule update --init"));
    for entry in listed {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let link =
            format!("(https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/{name})");
        assert!(readme.contains(&link), "总览没列 {name}");
        assert!(
            pages.iter().any(|page| page.text.contains(&link)),
            "没有一篇说 {name}"
        );
    }
}

/// 一篇里的标题在链接里怎么写：照 GitHub 的规矩，去掉标点、空格换成 `-`。
fn anchors(text: &str) -> Vec<String> {
    (text.lines())
        .filter(|line| line.starts_with('#'))
        .map(|line| {
            (line.trim_start_matches('#').trim().to_lowercase().chars())
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                .map(|c| if c == ' ' { '-' } else { c })
                .collect()
        })
        .collect()
}

#[test]
fn 要填的写法那张表_一种不少() {
    let pages = docs();
    let table = &pages
        .iter()
        .find(|page| page.name == "settings")
        .unwrap()
        .text;
    let mut kinds = 0;
    for page in &pages {
        let kind = &page.name;
        let field = format!("[[{kind}.field]]\nid = \"x\"\nlabel = \"x\"\n");
        let text =
            format!("protocol = 4\nname = \"a\"\nversion = \"1\"\n[[{kind}]]\nid = \"a\"\n{field}");
        let lost = Manifest::unread(&text);
        // 讲别的事的几篇（事件、设置……）不是一种 `[[…]]`
        let known =
            fr_plugin::manifest::knows_kind(kind) && !lost.iter().any(|key| key.contains(".field"));
        assert_eq!(
            known,
            table.contains(&format!("`[[{kind}.field]]`")),
            "{kind}：{lost:?}"
        );
        kinds += usize::from(known);
    }
    assert!(kinds >= 9, "{kinds}");
}

#[test]
fn 指到的文件和标题都在() {
    for page in all() {
        for (index, line) in page.text.lines().enumerate() {
            for rest in line.split("](").skip(1) {
                let link = rest.split(')').next().unwrap_or_default();
                if link.contains("://") {
                    continue;
                }
                let (target, anchor) = link.split_once('#').unwrap_or((link, ""));
                let file = match target.is_empty() {
                    true => page.file.clone(),
                    false => page.file.parent().unwrap().join(target),
                };
                let at = format!("{}.md 第 {} 行指到的不在：{link}", page.name, index + 1);
                assert!(file.exists(), "{at}");
                assert!(
                    anchor.is_empty() || anchors(&text_of(&file)).iter().any(|one| one == anchor),
                    "{at}"
                );
            }
        }
    }
}

// ---------- 字段都写到了 ----------

/// 源文件里的一个类型：字段在消息、清单里叫什么（`rename` 的照改过的）；枚举是各个取值和里面的字段。
fn names_in(source: &str, kind: &str) -> Vec<String> {
    let struct_head = format!("pub struct {kind} {{");
    let enum_head = format!("pub enum {kind} {{");
    let mut lines = (source.lines()).skip_while(|line| *line != struct_head && *line != enum_head);
    lines.next().unwrap_or_else(|| panic!("找不到类型 {kind}"));
    let mut names = Vec::new();
    let mut renamed: Option<String> = None;
    // 不认得的（`serde(other)`）、清单里写不了的（`skip`）不是一个取值；摊开的（`flatten`）看它自己的类型
    let mut unknown = false;
    for line in lines.take_while(|line| *line != "}") {
        let line = line.trim();
        if let Some((_, rest)) = line.split_once("rename = \"") {
            renamed = rest.split('"').next().map(str::to_string);
        }
        unknown |= ["other", "skip", "flatten"]
            .iter()
            .any(|one| line == format!("#[serde({one})]"));
        let word = line.trim_start_matches("pub ").trim_start_matches("r#");
        let end = word.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        let (word, rest) = word.split_at(end.unwrap_or(word.len()));
        // `name: 类型,`，或取值 `Name,`、`Name {`
        if word.is_empty() || !(rest.starts_with(": ") || rest == "," || rest == " {") {
            continue;
        }
        if std::mem::take(&mut unknown) {
            continue;
        }
        names.push(renamed.take().unwrap_or_else(|| snake(word)));
    }
    assert!(!names.is_empty(), "{kind} 一个字段都没找到");
    names
}

/// `RateLimited` → `rate_limited`。
fn snake(word: &str) -> String {
    let mut out = String::new();
    for (index, c) in word.char_indices() {
        if c.is_ascii_uppercase() && index > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// 类型里的字段、取值，文档里都有：写成 JSON 的键、TOML 的键，或放在反引号里。
#[test]
fn 字段都写到了() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let proto = text_of(&root.join("src/proto.rs"));
    let manifest = text_of(&root.join("src/manifest.rs"));
    let core = |file: &str| text_of(&root.join("../fr-core/src").join(file));
    let kinds = |source: &str| -> Vec<String> {
        (source.lines())
            .filter_map(|line| {
                line.strip_prefix("pub struct ")
                    .or(line.strip_prefix("pub enum "))
            })
            .filter_map(|rest| rest.strip_suffix(" {"))
            .map(str::to_string)
            .collect()
    };
    let listed = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    let wanted: Vec<(String, Vec<String>)> = vec![
        (proto.clone(), kinds(&proto)),
        (manifest.clone(), kinds(&manifest)),
        (core("form.rs"), listed(&["Kind", "Field"])),
        (
            core("preview.rs"),
            listed(&[
                "Accept",
                "Purpose",
                "Format",
                "Preview",
                "Sheet",
                "Look",
                "CellStyle",
                "Valign",
                "Merge",
            ]),
        ),
        (
            core("notice.rs"),
            listed(&["Notice", "SessionRef", "TaskRef"]),
        ),
        (core("export.rs"), listed(&["Exported", "Meta"])),
        (
            core("plugins.rs"),
            listed(&[
                "Target",
                "Outcome",
                "Insert",
                "Open",
                "Options",
                "Secrets",
                "SecretItem",
                "OptionItem",
            ]),
        ),
        (core("quota.rs"), listed(&["Window"])),
        (
            core("view.rs"),
            listed(&[
                "Changed", "Item", "Status", "Button", "Style", "Confirm", "Shape", "Column",
                "Align", "Row",
            ]),
        ),
        (core("shell.rs"), listed(&["Def", "Quote"])),
        (core("hosting.rs"), listed(&["Def"])),
        (
            core("forge.rs"),
            listed(&["State", "Review", "Outcome", "Request", "Check", "Checks"]),
        ),
        (
            core("program.rs"),
            listed(&["ResumeDef", "SetupDef", "ArgsDef", "ConfigDef"]),
        ),
        (
            core("agent.rs"),
            listed(&[
                "Caps",
                "Model",
                "Tier",
                "Mode",
                "Command",
                "Item",
                "ItemStatus",
                "Body",
                "ToolClass",
                "FileEdit",
                "Hunk",
                "Image",
                "Sub",
                "Todo",
                "TodoState",
                "EditOp",
                "Fail",
                "Status",
            ]),
        ),
    ];
    let text: String = all().into_iter().map(|page| page.text).collect();
    let mut missing = Vec::new();
    for (source, kinds) in &wanted {
        for kind in kinds {
            // `@` 开头的由 kuaid 写上，清单里不写
            let names = names_in(source, kind).into_iter();
            for name in names.filter(|name| !name.starts_with('@')) {
                let shown = [
                    format!("\"{name}\""),
                    format!("`{name}`"),
                    format!("{name} ="),
                    format!("[[{name}]]"),
                    format!(".{name}]"),
                    format!("[{name}]"),
                ];
                if !shown.iter().any(|one| text.contains(one)) {
                    missing.push(format!("{kind}.{name}"));
                }
            }
        }
    }
    assert!(missing.is_empty(), "文档里没写：{}", missing.join("、"));
}
