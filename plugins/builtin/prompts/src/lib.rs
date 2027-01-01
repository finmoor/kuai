//! 提示词：会话菜单里的「插入提示词…」、对话输入框里的 `/prompt 名称` 插进输入框，不发送；消息菜单里的
//! 「存为提示词…」；一个页面管增删改，从插入时的「管理提示词…」、快速打开里的「打开提示词」进。
//!
//! [`blanks`] 是提示词里要填的几处，[`book`] 存着的提示词。

mod blanks;
mod book;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use fr_core::form::{Field, Kind, Values};
use fr_core::plugins::{Insert, Open, Outcome, Target};
use fr_core::view::{Align, Block, Button, Changed, Column, Confirm, Row, Shape, Style};
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Host, Reply, after_reply};
use serde_json::{Value, json};

use blanks::{MOST, blanks, fill, literal};
use book::{Book, Prompt, put};

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: include_str!("../plugin.toml"),
    icons: &[("icon.svg", include_str!("../icons/icon.svg"))],
    agent: || Prompts::new(data()),
    shelf: true,
}];

const PAGE: &str = "prompts/prompts";
/// 插入时挑哪个，最后一项「管理提示词…」；提示词的编号没有叫这个的
const MANAGE: &str = "manage";

/// 数据放哪。kuaid 会说；没说的（直接运行的）用临时目录。
fn data() -> PathBuf {
    (std::env::var_os("KUAI_PLUGIN_DATA").filter(|dir| !dir.is_empty())).map_or_else(
        || std::env::temp_dir().join("kuai-plugin-prompts"),
        PathBuf::from,
    )
}

struct Prompts {
    /// 自己，回答以后还要做的带着它
    me: Weak<Prompts>,
    /// 原来存在哪，搬过去就不用了
    dir: PathBuf,
    host: OnceLock<Host>,
    /// 头一次用到时读。读不了的不当成没有，下次再读
    book: Mutex<Option<Book>>,
    /// 别的主机上改了：用之前再读
    stale: AtomicBool,
    /// 开着的页面
    views: Mutex<HashMap<String, View>>,
}

/// 开着的一个页面。
struct View {
    english: bool,
    item: String,
    /// 上一次发出去的
    last: Changed,
    /// `view.open` 已经回答了；这之前不说变了的
    answered: bool,
}

/// 照语言选一句。
fn say(english: bool, zh: impl Into<String>, en: impl Into<String>) -> String {
    if english { en.into() } else { zh.into() }
}

fn english(by: &By) -> bool {
    by.lang == "en"
}

fn missing(zh: &str, en: &str) -> RpcError {
    RpcError::new(RpcError::MISSING, zh).en(en)
}

fn gone() -> RpcError {
    missing("此提示词已被删除", "This prompt has been deleted")
}

/// 填的 `id` 这一格。
fn text<'a>(values: &'a Values, id: &str) -> &'a str {
    values.get(id).and_then(Value::as_str).unwrap_or_default()
}

fn to_page() -> Outcome {
    let open = Open {
        page: PAGE.into(),
        ..Open::default()
    };
    Outcome {
        open: Some(open),
        ..Outcome::default()
    }
}

impl Prompts {
    fn new(dir: PathBuf) -> Arc<Prompts> {
        Arc::new_cyclic(|me| Prompts {
            me: me.clone(),
            dir,
            host: OnceLock::new(),
            book: Mutex::default(),
            stale: AtomicBool::new(false),
            views: Mutex::default(),
        })
    }

    fn log(&self, text: &str) {
        if let Some(host) = self.host.get() {
            host.log(text);
        }
    }

    fn host(&self) -> Reply<&Host> {
        self.host.get().ok_or_else(RpcError::cancelled)
    }

    /// 用一下存着的提示词。里面不能问用户：别的请求都在等。
    fn with<T>(&self, work: impl FnOnce(&mut Book) -> T) -> Reply<T> {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        // 先记成读过了再读：读的时候又变了的，下次再读
        let stale = self.stale.swap(false, Ordering::SeqCst);
        let book = match &mut *book {
            Some(book) if !stale => book,
            old => {
                let read = Book::open(self.host()?, &self.dir, &|text| self.log(text));
                old.insert(read.inspect_err(|_| self.stale.store(true, Ordering::SeqCst))?)
            }
        };
        Ok(work(book))
    }

    /// 改了存下。
    fn change(&self, work: impl FnOnce(&mut Vec<Prompt>)) -> Reply<()> {
        let host = self.host()?;
        self.with(|book| book.change(host, work))?
    }

    fn known(&self, id: &str) -> Reply<Prompt> {
        self.with(|book| book.find(id).cloned())?.ok_or_else(gone)
    }

    /// 弹一个框问用户，等他填好。取消了、没人在场是 [`RpcError::CANCELLED`]。
    fn ask(&self, by: &By, ask: HostAsk) -> Reply<Values> {
        self.host()?.ask(&HostAsk {
            ask: by.ask.clone(),
            ..ask
        })
    }

    /// 问名称和内容，存下。`was` 是先填上的，有 `id` 的是修改。名称和别的一样的写在那一格，接着改。
    fn edit(&self, by: &By, title: String, was: &Prompt) -> Reply<()> {
        let en = english(by);
        let fields = vec![
            Field {
                id: "name".into(),
                label: say(en, "名称", "Name"),
                required: true,
                ..Field::default()
            },
            Field {
                id: "text".into(),
                label: say(en, "内容", "Prompt"),
                required: true,
                multiline: true,
                hint: say(
                    en,
                    "插入前要填写的部分写成 {{名称}} 或 {{名称=默认值}}；{{ 要原样保留的，写成 \\{{。",
                    "Write {{name}} or {{name=default}} for the parts to fill in before inserting, and \\{{ for a literal {{.",
                ),
                ..Field::default()
            },
        ];
        let mut ask = HostAsk {
            title,
            fields,
            values: [
                ("name".into(), json!(was.name)),
                ("text".into(), json!(was.text)),
            ]
            .into(),
            confirm: say(en, "保存", "Save"),
            ..HostAsk::default()
        };
        let host = self.host()?;
        loop {
            let values = self.ask(by, ask.clone())?;
            let (name, content) = (text(&values, "name"), text(&values, "text"));
            let mut errors = BTreeMap::new();
            if blanks(content).len() > MOST {
                let why = say(
                    en,
                    format!("要填写的部分最多 {MOST} 处"),
                    format!("No more than {MOST} parts to fill in"),
                );
                errors.insert("text".to_string(), why);
            }
            // 看有没有重名和存下一口气做完：两端同时加同名的，只成一个
            let saved = self.with(|book| {
                if book.taken(name, &was.id) {
                    let why = say(en, "已有同名的提示词", "Another prompt has this name");
                    errors.insert("name".to_string(), why);
                }
                let save = |items: &mut Vec<Prompt>| put(items, &was.id, name, content);
                (errors.is_empty()).then(|| book.change(host, save))
            })?;
            if let Some(saved) = saved {
                return saved;
            }
            (ask.values, ask.errors) = (values, errors);
        }
    }

    /// 用哪个：后面写了名称、只对得上一个的不用问。选了「管理提示词…」的是 None。
    fn pick(&self, target: &Target, by: &By) -> Reply<Option<Prompt>> {
        let en = english(by);
        let typed = target.text.as_str();
        let (found, all) = self.with(|book| {
            let found = match target.kind == "input" && !typed.is_empty() {
                true => book.matching(typed),
                false => Vec::new(),
            };
            let all = if found.is_empty() {
                book.sorted()
            } else {
                found.clone()
            };
            let own = |all: Vec<&Prompt>| all.into_iter().cloned().collect::<Vec<_>>();
            (own(found), own(all))
        })?;
        if let [one] = &found[..] {
            return Ok(Some(one.clone()));
        }
        let first = all.first().ok_or_else(gone)?;
        let mut options: Vec<String> = all.iter().map(|one| one.id.clone()).collect();
        let mut option_names: Vec<String> = all.iter().map(|one| one.name.clone()).collect();
        options.push(MANAGE.into());
        option_names.push(say(en, "管理提示词…", "Manage prompts…"));
        let none = !typed.is_empty() && found.is_empty();
        let field = Field {
            id: "id".into(),
            label: say(en, "提示词", "Prompt"),
            kind: Kind::Choice,
            options,
            option_names,
            required: true,
            ..Field::default()
        };
        let ask = HostAsk {
            title: say(en, "插入提示词", "Insert prompt"),
            text: match none {
                true => say(
                    en,
                    format!("没有名称含「{typed}」的提示词。"),
                    format!("No prompt matches “{typed}”."),
                ),
                false => String::new(),
            },
            values: [("id".into(), json!(first.id))].into(),
            fields: vec![field],
            confirm: say(en, "插入", "Insert"),
            ..HostAsk::default()
        };
        let values = self.ask(by, ask)?;
        match text(&values, "id") {
            MANAGE => Ok(None),
            id => self.known(id).map(Some),
        }
    }

    fn insert(&self, target: &Target, by: &By) -> Reply<Outcome> {
        let en = english(by);
        if self.with(|book| book.is_empty())? {
            return Ok(Outcome {
                message: say(en, "请先添加提示词", "Add a prompt first"),
                ..to_page()
            });
        }
        let Some(one) = self.pick(target, by)? else {
            return Ok(to_page());
        };
        let asked = blanks(&one.text);
        let mut filled = Values::new();
        if !asked.is_empty() {
            let field = |(at, (name, _)): (usize, &(&str, &str))| Field {
                id: format!("v{at}"),
                label: name.to_string(),
                ..Field::default()
            };
            let value = |(at, (_, value)): (usize, &(&str, &str))| (format!("v{at}"), json!(value));
            let ask = HostAsk {
                title: one.name.clone(),
                fields: asked.iter().enumerate().map(field).collect(),
                values: asked.iter().enumerate().map(value).collect(),
                confirm: say(en, "插入", "Insert"),
                ..HostAsk::default()
            };
            filled = self.ask(by, ask)?;
        }
        let whole = fill(&one.text, |name| {
            let at = asked.iter().position(|(one, _)| *one == name);
            at.map_or("", |at| text(&filled, &format!("v{at}")))
        });
        // 问的时候被删了的、次数存不下的照样插入
        let counted = self.change(|items| {
            if let Some(was) = items.iter_mut().find(|was| was.id == one.id) {
                was.used += 1;
            }
        });
        if let Err(err) = counted {
            self.log(&err.message);
        }
        self.refresh();
        Ok(Outcome {
            insert: Some(Insert {
                text: whole,
                ..Insert::default()
            }),
            ..Outcome::default()
        })
    }

    /// 「存为提示词…」。
    fn keep(&self, target: &Target, by: &By) -> Reply<Outcome> {
        if target.cut {
            return Err(RpcError::other("此消息过长，无法存为提示词")
                .en("This message is too long to save as a prompt"));
        }
        let en = english(by);
        let was = Prompt {
            text: literal(&target.text),
            ..Prompt::default()
        };
        self.edit(by, say(en, "存为提示词", "Save as prompt"), &was)?;
        self.refresh();
        Ok(Outcome {
            message: say(en, "已存为提示词", "Prompt saved"),
            ..Outcome::default()
        })
    }

    /// 在另一个线程上做：读消息的线程不能等锁，拿着锁的人可能正等 kuaid 回答。
    fn aside(&self, work: impl FnOnce(&Prompts) + Send + 'static) {
        if let Some(me) = self.me.upgrade() {
            std::thread::spawn(move || work(&me));
        }
    }

    fn views(&self) -> MutexGuard<'_, HashMap<String, View>> {
        self.views.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 页面现在该是什么样。
    fn show(&self, en: bool, item: &str) -> Reply<Changed> {
        let rows = self.with(|book| {
            let row = |one: &Prompt| row(one, en);
            book.sorted().into_iter().map(row).collect::<Vec<_>>()
        })?;
        let column = |name| Column { name, align: None };
        let what = match rows.is_empty() {
            true => Shape::Text {
                text: say(
                    en,
                    "暂无提示词。添加后，可在会话的菜单中插入，或在对话的输入框中输入 `/prompt`。",
                    "No prompts. Once added, insert them from a session's menu or type `/prompt` in the input box of a chat.",
                ),
            },
            false => Shape::Table {
                columns: vec![
                    column(say(en, "名称", "Name")),
                    column(say(en, "内容", "Prompt")),
                    Column {
                        name: say(en, "使用次数", "Uses"),
                        align: Some(Align::Right),
                    },
                ],
                rows,
            },
        };
        let add = Button {
            id: "add".into(),
            text: say(en, "添加提示词…", "Add prompt…"),
            style: Some(Style::Primary),
            confirm: None,
        };
        Ok(Changed {
            item: Some(item.to_string()),
            buttons: Some(vec![add]),
            blocks: Some(vec![Block {
                id: String::new(),
                what,
            }]),
            ..Changed::default()
        })
    }

    /// 开着的页面都重新算一遍，变了的几样发出去。
    fn refresh(&self) {
        // 一直占着：先算的先发，后算的不会被盖住
        for (key, view) in self.views().iter_mut().filter(|(_, view)| view.answered) {
            self.again(key, view);
        }
    }

    fn again(&self, key: &str, view: &mut View) {
        let now = match self.show(view.english, &view.item) {
            Ok(now) => now,
            Err(err) => return self.log(&err.message),
        };
        let last = std::mem::replace(&mut view.last, now.clone());
        let parts = Changed {
            item: now.item.filter(|_| view.last.item != last.item),
            buttons: now.buttons.filter(|_| view.last.buttons != last.buttons),
            blocks: now.blocks.filter(|_| view.last.blocks != last.blocks),
            ..Changed::default()
        };
        if let Some(host) = self.host.get().filter(|_| !parts.is_empty()) {
            let key = key.to_string();
            host.view_changed(&ViewChanged { key, parts });
        }
    }
}

/// 表格里的一行。
fn row(one: &Prompt, en: bool) -> Row {
    let button = |id: &str, zh: &str, english: &str| Button {
        id: id.into(),
        text: say(en, zh, english),
        ..Button::default()
    };
    let name = &one.name;
    let words: Vec<&str> = one.text.split_whitespace().collect();
    Row {
        id: one.id.clone(),
        cells: vec![
            name.clone(),
            words.join(" ").chars().take(200).collect(),
            one.used.to_string(),
        ],
        buttons: vec![
            button("copy", "复制", "Copy"),
            button("edit", "修改…", "Edit…"),
            Button {
                confirm: Some(Confirm {
                    title: say(en, format!("删除「{name}」？"), format!("Delete “{name}”?")),
                    text: say(en, "此操作无法撤销。", "This cannot be undone."),
                    button: say(en, "删除", "Delete"),
                }),
                ..button("drop", "删除", "Delete")
            },
        ],
    }
}

impl Agent for Prompts {
    fn initialize(&self, _: Initialize, host: Host) -> Initialized {
        let _ = self.host.set(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn command_run(&self, run: CommandRun) -> Reply<Outcome> {
        let CommandRun {
            command,
            target,
            by,
        } = run;
        match command.as_str() {
            "insert" => self.insert(&target, &by),
            "save" => self.keep(&target, &by),
            "open" => Ok(to_page()),
            _ => Err(RpcError::unsupported()),
        }
    }

    fn view_open(&self, open: ViewOpen) -> Reply<ViewContent> {
        let id = format!("{}{}", open.page, open.panel);
        if id != "prompts" {
            return Err(missing(
                &format!("没有这个页面：{id}"),
                &format!("No such page: {id}"),
            ));
        }
        let mut views = self.views();
        let english = english(&open.by);
        let parts = self.show(english, &open.item)?;
        let view = View {
            english,
            item: open.item,
            last: parts.clone(),
            answered: false,
        };
        views.insert(open.key.clone(), view);
        let (me, key) = (self.me.clone(), open.key);
        after_reply(move || {
            let Some(me) = me.upgrade() else { return };
            if let Some(view) = me.views().get_mut(&key) {
                view.answered = true;
                me.again(&key, view);
            }
        });
        Ok(ViewContent {
            parts,
            terminal: None,
        })
    }

    fn view_select(&self, select: ViewSelect) -> Reply<Changed> {
        let mut views = self.views();
        let view = views.get_mut(&select.key).ok_or_else(closed)?;
        view.item = select.item.clone();
        self.again(&select.key, view);
        Ok(Changed {
            item: Some(select.item),
            ..Changed::default()
        })
    }

    fn view_action(&self, action: ViewAction) -> Reply<Outcome> {
        if !self.views().contains_key(&action.key) {
            return Err(closed());
        }
        let (by, item) = (&action.by, action.item.as_str());
        let en = english(by);
        let mut done = Outcome::default();
        match action.action.as_str() {
            "add" => {
                let title = say(en, "添加提示词", "Add prompt");
                self.edit(by, title, &Prompt::default())?;
            }
            "edit" => {
                let was = self.known(item)?;
                self.edit(by, say(en, "修改提示词", "Edit prompt"), &was)?;
            }
            "copy" => done.copy = self.known(item)?.text,
            "drop" => self.change(|items| items.retain(|one| one.id != item))?,
            other => {
                return Err(missing(
                    &format!("没有这个操作：{other}"),
                    &format!("No such action: {other}"),
                ));
            }
        }
        self.refresh();
        Ok(done)
    }

    fn view_close(&self, close: ViewClose) {
        self.aside(move |me| drop(me.views().remove(&close.key)));
    }

    fn share_changed(&self, _: ShareChanged) {
        self.stale.store(true, Ordering::SeqCst);
        self.aside(|me| me.refresh());
    }
}

fn closed() -> RpcError {
    missing("页面已关闭", "The page is closed")
}

#[cfg(test)]
mod tests;
