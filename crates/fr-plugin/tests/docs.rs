//! 开发文档（`plugins/README.md`、`plugins/docs/`）和代码对得上：
//!
//! - ` ```json ` 里是一条条完整的消息：照各个方法的类型读得进去，没有类型里没有的键；kuaid 发的和它真写
//!   出来的一样。` ```json <类型名> ` 里是消息里的一段
//! - ` ```toml ` 里是清单或清单里的一段：装得上，没有写错的键
//! - 方法、功能点、字段、条目的种类都写到了；每篇照一个样子；指到的文件都在；每个外挂插件都有一篇说它

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fr_core::agent::Caps;
use fr_core::export::Exported;
use fr_core::plugins::{Options, Outcome};
use fr_core::preview::Preview;
use fr_core::view::{self, Item};
use fr_plugin::manifest::{Group, Manifest};
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::unread::unread;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

// ---------- 各个方法带什么 ----------

type Check = fn(&Value) -> Result<(), String>;

/// 照 `T` 读得进去，没有多出来的键。
fn read<T: DeserializeOwned + PartialEq>(value: &Value) -> Result<(), String> {
    match unread::<T>(value)?.join("、") {
        extra if extra.is_empty() => Ok(()),
        extra => Err(format!("类型里没有：{extra}")),
    }
}

/// 另外和代码写出来的一样：kuaid 发出去的就是这个样子。
fn exact<T: DeserializeOwned + PartialEq + Serialize>(value: &Value) -> Result<(), String> {
    read::<T>(value)?;
    let sent: T = serde_json::from_value(value.clone()).map_err(|err| err.to_string())?;
    match json!(sent) {
        sent if sent == *value => Ok(()),
        sent => Err(format!("kuaid 发的是 {sent}")),
    }
}

/// 没有别的要说的：`{}`。
fn nothing(value: &Value) -> Result<(), String> {
    match *value == json!({}) {
        true => Ok(()),
        false => Err("要是 {}".to_string()),
    }
}

/// kuaid 发给插件的：方法、参数、回答（通知没有）。
const FROM_KUAID: &[(&str, Check, Option<Check>)] = &[
    ("initialize", exact::<Initialize>, Some(read::<Initialized>)),
    ("session.open", exact::<SessionOpen>, Some(nothing)),
    ("session.close", exact::<SessionClose>, None),
    ("bind.set", exact::<BindSet>, None),
    (
        "config.resolve",
        exact::<ConfigAsk>,
        Some(read::<ConfigResolved>),
    ),
    ("launch", exact::<LaunchAsk>, Some(read::<Plan>)),
    ("resume", exact::<LaunchAsk>, Some(read::<Plan>)),
    ("locate", exact::<LocateAsk>, Some(read::<Located>)),
    ("records.read", exact::<RecordsAsk>, Some(read::<Records>)),
    ("records.image", exact::<ImageAsk>, Some(read::<ImageData>)),
    (
        "sessions.list",
        exact::<SessionsAsk>,
        Some(read::<Sessions>),
    ),
    (
        "handoff.path",
        exact::<HandoffAsk>,
        Some(read::<HandoffPath>),
    ),
    ("caps", exact::<CapsQuery>, Some(read::<Caps>)),
    ("quota", exact::<QuotaQuery>, Some(read::<QuotaRead>)),
    ("view", exact::<ViewAsk>, Some(read::<View>)),
    ("act.send", exact::<ActSend>, Some(nothing)),
    ("act.interrupt", exact::<ActInterrupt>, Some(nothing)),
    ("act.answer", exact::<ActAnswer>, Some(nothing)),
    ("option.set", exact::<OptionSet>, Some(nothing)),
    ("preview.open", exact::<PreviewAsk>, Some(read::<Preview>)),
    ("hosts.list", exact::<HostsAsk>, Some(read::<HostsListed>)),
    (
        "reach.command",
        exact::<ReachAsk>,
        Some(read::<ReachCommand>),
    ),
    ("connect.test", exact::<ConnectTest>, Some(read::<Tested>)),
    (
        "connect.open",
        exact::<ConnectOpen>,
        Some(read::<ConnectOpened>),
    ),
    ("connect.close", exact::<ConnectClose>, None),
    ("files.open", exact::<FilesOpen>, Some(read::<FilesOpened>)),
    ("files.list", exact::<FilesAt>, Some(read::<FilesListed>)),
    ("files.stat", exact::<FilesAt>, Some(read::<FileEntry>)),
    ("files.get", exact::<FilesGet>, Some(nothing)),
    ("files.put", exact::<FilesPut>, Some(nothing)),
    ("files.mkdir", exact::<FilesAt>, Some(nothing)),
    ("files.rename", exact::<FilesRename>, Some(nothing)),
    ("files.chmod", exact::<FilesChmod>, Some(nothing)),
    ("files.remove", exact::<FilesRemove>, Some(nothing)),
    ("files.close", exact::<FilesClose>, None),
    ("notify.send", exact::<NotifySend>, Some(nothing)),
    ("events.push", exact::<EventsPush>, Some(nothing)),
    ("trigger.watch", exact::<TriggerWatch>, Some(nothing)),
    ("trigger.unwatch", exact::<TriggerUnwatch>, Some(nothing)),
    (
        "export.render",
        exact::<ExportRender>,
        Some(read::<Exported>),
    ),
    ("command.run", exact::<CommandRun>, Some(read::<Outcome>)),
    ("link.open", exact::<LinkOpen>, Some(read::<Outcome>)),
    (
        "mention.list",
        exact::<MentionList>,
        Some(read::<MentionsListed>),
    ),
    ("view.open", exact::<ViewOpen>, Some(content)),
    ("view.select", exact::<ViewSelect>, Some(content)),
    ("view.action", exact::<ViewAction>, Some(read::<Outcome>)),
    ("view.close", exact::<ViewClose>, None),
    ("field.options", exact::<FieldAsk>, Some(read::<Options>)),
    ("ping", any, None),
    ("cancel", exact::<Cancel>, None),
];

/// 插件发给 kuaid 的。
const FROM_PLUGIN: &[(&str, Check, Option<Check>)] = &[
    ("pong", any, None),
    ("host.sessions", nothing, Some(exact::<HostSessions>)),
    (
        "host.notice",
        read::<HostNotice>,
        Some(exact::<HostNoticed>),
    ),
    ("host.ask", read::<HostAsk>, Some(exact::<HostAnswer>)),
    ("host.progress", read::<HostProgress>, None),
    ("host.keep.get", read::<HostKeep>, Some(exact::<HostKept>)),
    ("host.keep.set", read::<HostKeep>, Some(nothing)),
    ("host.keep.delete", read::<HostKeep>, Some(nothing)),
    ("host.log", read::<HostLog>, None),
    ("records.dirty", read::<RecordsDirty>, None),
    ("trigger.fired", read::<TriggerFired>, None),
    ("trigger.state", read::<TriggerState>, None),
    ("connect.state", exact::<ConnectState>, None),
    ("view.changed", changed, None),
];

/// 页面的内容。写坏的块读得进去（当不认得的），另外查。
fn content(value: &Value) -> Result<(), String> {
    read::<ViewContent>(value)?;
    blocks(&value["blocks"])
}

fn changed(value: &Value) -> Result<(), String> {
    read::<ViewChanged>(value)?;
    blocks(&value["blocks"])
}

fn block(value: &Value) -> Result<(), String> {
    blocks(&json!([value]))
}

fn blocks(value: &Value) -> Result<(), String> {
    match view::faults(value).join("、") {
        faults if faults.is_empty() => Ok(()),
        faults => Err(faults),
    }
}

/// 没有类型的（心跳）。
fn any(_: &Value) -> Result<(), String> {
    Ok(())
}

/// ` ```json <类型名> ` 里写的一段。
const PIECES: &[(&str, Check)] = &[
    ("RecItem", read::<RecItem>),
    ("AskView", read::<AskView>),
    ("Panel", read::<Panel>),
    ("Preview", read::<Preview>),
    ("Block", block),
    ("Item", read::<Item>),
];

fn method(name: &str) -> Option<&'static (&'static str, Check, Option<Check>)> {
    (FROM_KUAID.iter().chain(FROM_PLUGIN)).find(|(known, ..)| *known == name)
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
                let (_, check) = (PIECES.iter().find(|(name, _)| *name == piece.trim()))
                    .unwrap_or_else(|| panic!("{at}：没有这个类型：{piece}"));
                for value in &values {
                    check(value).unwrap_or_else(|err| panic!("{at}：{err}\n{value}"));
                }
                continue;
            }
            // 这一块里问了还没答的：编号 → 方法
            let mut open: BTreeMap<u64, &(&str, Check, Option<Check>)> = BTreeMap::new();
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
                    known.1(&value["params"]).unwrap_or_else(|err| wrong(err));
                    asked.insert(known.0);
                    match (id, known.2) {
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
                known.2.unwrap()(&value["result"]).unwrap_or_else(|err| wrong(err));
                answered.insert(known.0);
            }
            assert!(
                open.is_empty(),
                "{at}：问了没答：{:?}",
                open.values().map(|one| one.0).collect::<Vec<_>>()
            );
        }
    }
    for (name, _, reply) in FROM_KUAID.iter().chain(FROM_PLUGIN) {
        assert!(asked.contains(name), "文档里没有 {name} 的例子");
        assert!(
            reply.is_none() || answered.contains(name),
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
            assert!(
                FROM_KUAID.iter().any(|(known, ..)| *known == name),
                "{name}"
            );
            found += 1;
        }
    }
    // 表里另有 initialize：架子自己答
    assert_eq!(found + 1, FROM_KUAID.len());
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

/// 每篇一个样子：能做什么、清单、消息、时限和出错、调试、哪个外挂插件。
#[test]
fn 各篇照模板写_功能点_插件都写到了() {
    let pages = docs();
    for page in pages.iter().filter(|page| page.name != "protocol") {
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

    // 总览里列着每一篇、每个插件；每个外挂插件有一篇说它
    let readme = text_of(&plugins().join("README.md"));
    for page in &pages {
        assert!(
            readme.contains(&format!("(docs/{}.md)", page.name)),
            "{}",
            page.name
        );
    }
    for entry in std::fs::read_dir(plugins().join("extra")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            readme.contains(&format!("(extra/{name})")),
            "总览没列 {name}"
        );
        let link = format!("(../extra/{name})");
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
            listed(&["Purpose", "Format", "Preview", "Sheet"]),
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
            for name in names_in(source, kind) {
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
