//! 插件带来的东西：一个列表，按种类分（命令、文件系统、主机来源……）。kuaid 照能用的插件算，随
//! [`crate::program::Hosted`] 推给各端，各端按种类取自己要的（[`of`]）。
//!
//! 加一种：清单里加一节（`fr-plugin` 的 `manifest.rs`），这里的 [`What`] 加一个变体。各种的名字、启用前
//! 怎么说（[`label`]、[`does`]）已经写全了，没接上的也在里面。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

use crate::form::Field;
use crate::i18n::{tr, trc};

/// 哪一端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    /// 电脑版
    Desktop,
    /// 网页
    Web,
    /// 手机
    Mobile,
    /// 命令行
    Cli,
}

impl Client {
    pub const ALL: [Client; 4] = [Client::Desktop, Client::Web, Client::Mobile, Client::Cli];

    pub fn id(self) -> &'static str {
        match self {
            Client::Desktop => "desktop",
            Client::Web => "web",
            Client::Mobile => "mobile",
            Client::Cli => "cli",
        }
    }

    /// 握手时报的名字（`HelloAsk::client`），后面接 `/<版本>`。
    fn name(self) -> &'static str {
        match self {
            Client::Desktop => "kuai",
            Client::Web => "kuai-web",
            Client::Mobile => "kuai-mobile",
            Client::Cli => "kuai-cli",
        }
    }

    /// 这个进程是哪一端：各端启动时设（[`Client::set`]），没设是电脑版。
    pub fn here() -> Client {
        Client::ALL[usize::from(HERE.load(Ordering::Relaxed)) % Client::ALL.len()]
    }

    /// 这个进程是这一端。
    pub fn set(self) {
        HERE.store(self as u8, Ordering::Relaxed);
    }

    /// 握手时怎么报自己：`kuai/<版本>`。
    pub fn hello() -> String {
        format!("{}/{}", Client::here().name(), env!("CARGO_PKG_VERSION"))
    }

    /// 握手时报的名字是哪一端；没报的、不认得的是 None。
    pub fn of(hello: &str) -> Option<Client> {
        let name = hello.split('/').next().unwrap_or_default();
        Client::ALL.into_iter().find(|one| one.name() == name)
    }
}

static HERE: AtomicU8 = AtomicU8::new(Client::Desktop as u8);

/// 插件带来的一样东西。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub plugin: String,
    /// 清单里的编号；别处写成 `插件/编号`（[`Offer::key`]）
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 英文名：各端照自己的语言写（[`Offer::shown`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name_en: String,
    /// 图标：SVG 的文字，单色，当遮罩上色。不内联进网页
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// 只在这几端上有；空的是都有
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<Client>,
    /// 用它时要人填的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// 随 Kuai 提供的插件带来的（[`Offer::by`]）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub builtin: bool,
    #[serde(flatten)]
    pub what: What,
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// 是哪一种，和这一种自己的几样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum What {
    /// 菜单里的命令
    Command {
        /// 放在哪几处（[`WHERES`] 里的），也是对着的那种对象（[`Target::kind`](crate::plugins::Target::kind)）
        #[serde(default, rename = "where")]
        wheres: Vec<String>,
        /// 放在输入框里的：打 `/` 和它运行，见 [`slashes`]
        #[serde(default, skip_serializing_if = "String::is_empty")]
        slash: String,
    },
    /// 对话能导出成的格式
    Export {
        /// 文件的扩展名，不带点
        extension: String,
    },
    /// 文件预览
    Preview {
        /// 扩展名，小写、不带点
        extensions: Vec<String>,
        /// 能当文字打开的（`.ipynb`）也先给预览看
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        first: bool,
    },
    /// 能当目录打开的文件：把它当 `repo` 用 `fs.*` 看里面
    Files {
        /// 后缀，小写、不带点，可以有两节（`tar.gz`）
        extensions: Vec<String>,
    },
    /// 通知渠道
    Notify {},
    /// 通知类型
    Notice {
        /// 新加的通知渠道默认勾上它
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        default: bool,
    },
    /// 触发器
    Trigger {},
    /// 定时任务运行什么（[`crate::steps::Job`]）
    Job {},
    /// 定时任务运行前后的步骤（[`crate::steps::Step`]）
    Step {
        /// 能放在哪
        #[serde(default)]
        when: Vec<crate::steps::When>,
    },
    /// 运行环境：程序放在里面运行（[`crate::runners`]）
    Runner {},
    /// 主机来源
    Hosts {},
    /// 接入方式：不经 ssh 连主机
    Reach {},
    /// 连接方式：远程页里不经 ssh 的主机（[`crate::connect`]）
    Connect(crate::connect::Way),
    /// 终端、对话、提交说明里认的链接（[`crate::link_rule`]）
    Link {
        /// 正则（regex-lite 的写法）
        pattern: String,
        /// 点了打开的网址，插件的设置已经代好，剩下 `{web}`、`{0}`、`{1}`……；空的点了交给插件
        #[serde(default, skip_serializing_if = "String::is_empty")]
        url: String,
        /// 只在这几家程序的终端、对话里认；空的是哪都认
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        programs: Vec<String>,
    },
    /// 输入框里打 `@` 时的候选
    Mention {},
    /// 密钥来源：密码可以写成引用（[`crate::secrets::SecretRef`]），要用时向它取。不看 `clients`
    Secret {},
    /// 一种 shell（[`crate::shell`]）。各端都要认它的提示符，不看 `clients`
    Shell(crate::shell::Def),
    /// 标题栏上的一个页面（[`crate::view`]）
    Page {
        /// 放在标题栏上（手机上是首页的「插件」）
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        bar: bool,
    },
    /// 别处的一块（[`crate::view`]）
    Panel {
        /// 在哪：`session`，会话详情里的一节
        #[serde(default, rename = "where")]
        place: String,
    },
    /// 托管平台（[`crate::hosting`]、[`crate::forge`]）。指定、认主机名都不分端，不看 `clients`
    Forge(crate::hosting::Def),
    /// 自带的技能（[`crate::skills`]）：放进各程序的技能目录，由用户开关
    Skill {},
    /// 自带的 MCP 服务（[`crate::mcp`]）：进清单，由用户开关
    Mcp {
        /// 运行什么、连哪里，启用前给人看
        #[serde(default)]
        at: String,
    },
    /// 技能、MCP 服务的目录（[`crate::source::Kind::Plugin`]）
    Catalog {
        #[serde(default)]
        has: Vec<crate::source::What>,
    },
    /// AI 会话开头多带的一段（[`crate::plugins::Background`]）
    Context {},
    /// 这一版不认得的
    #[default]
    #[serde(other)]
    Unknown,
}

impl What {
    /// 种类的编号，就是清单里那一节的名字。
    pub fn kind(&self) -> &'static str {
        match self {
            What::Command { .. } => "command",
            What::Export { .. } => "export",
            What::Preview { .. } => "preview",
            What::Files { .. } => "files",
            What::Notify {} => "notify",
            What::Notice { .. } => "notice",
            What::Trigger {} => "trigger",
            What::Job {} => "job",
            What::Step { .. } => "step",
            What::Runner {} => "runner",
            What::Hosts {} => "hosts",
            What::Reach {} => "reach",
            What::Connect(_) => "connect",
            What::Link { .. } => "link",
            What::Mention {} => "mention",
            What::Secret {} => "secret",
            What::Shell(_) => "shell",
            What::Page { .. } => "page",
            What::Panel { .. } => "panel",
            What::Forge(_) => "forge",
            What::Mcp { .. } => "mcp",
            What::Skill {} => "skill",
            What::Catalog { .. } => "catalog",
            What::Context {} => "context",
            What::Unknown => "",
        }
    }

    /// 能打开哪些后缀的文件；不是打开文件的没有。
    pub fn extensions(&self) -> &[String] {
        match self {
            What::Preview { extensions, .. } | What::Files { extensions } => extensions,
            _ => &[],
        }
    }
}

impl Offer {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        crate::i18n::either(&self.name, &self.name_en, &self.id)
    }

    /// `插件/编号`。
    pub fn key(&self) -> String {
        format!("{}/{}", self.plugin, self.id)
    }

    /// 界面上写是哪个插件的；随 Kuai 提供的是空的，不写。
    pub fn by(&self) -> &str {
        match self.builtin {
            true => "",
            false => &self.plugin,
        }
    }

    /// 能不能打开后缀 `extension` 的文件。
    pub fn opens(&self, extension: &str) -> bool {
        self.what.extensions().iter().any(|one| one == extension)
    }

    /// 这一端上有没有。
    pub fn fits(&self, client: Client) -> bool {
        self.clients.is_empty() || self.clients.contains(&client)
    }
}

/// 种类给人看的名字；不认得的写编号。
pub fn label(kind: &str) -> &str {
    match kind {
        "agent" => tr("AI 程序"),
        "command" => trc("插件", "命令"),
        "export" => tr("导出格式"),
        "preview" => tr("文件预览"),
        "files" => trc("插件", "文件系统"),
        "notify" => tr("通知渠道"),
        "notice" => trc("插件", "通知类型"),
        "trigger" => trc("插件", "触发器"),
        "hosts" => tr("主机来源"),
        "reach" => tr("接入方式"),
        "link" => tr("链接识别"),
        "mention" => tr("@ 候选"),
        "shell" => "Shell",
        "page" => tr("页面"),
        "panel" => tr("面板"),
        "connect" => tr("连接方式"),
        "secret" => tr("密钥来源"),
        "runner" => tr("运行环境"),
        "forge" => tr("托管平台"),
        "job" => tr("任务种类"),
        "step" => tr("任务步骤"),
        "mcp" => tr("MCP 服务"),
        "skill" => tr("技能"),
        "catalog" => tr("技能和 MCP 目录"),
        "context" => tr("背景资料"),
        other => other,
    }
}

/// 插件库照用途分的几类，照先后。
pub const PLACES: [&str; 7] = [
    "remote", "session", "git", "files", "task", "notice", "page",
];

/// 一种归哪一类；这一版不认得的种类是空的。
pub fn place(kind: &str) -> &'static str {
    match kind {
        "connect" | "hosts" | "reach" | "secret" => "remote",
        "agent" | "mcp" | "skill" | "catalog" | "context" | "runner" | "shell" | "link"
        | "mention" | "panel" | "export" => "session",
        "forge" | "command" => "git",
        "preview" | "files" => "files",
        "job" | "step" | "trigger" => "task",
        "notify" | "notice" => "notice",
        "page" => "page",
        _ => "",
    }
}

pub fn place_label(place: &str) -> &str {
    match place {
        "remote" => tr("远程"),
        "session" => tr("会话"),
        "git" => "Git",
        "files" => tr("文件"),
        "task" => tr("定时任务"),
        "notice" => tr("通知"),
        "page" => tr("页面"),
        other => other,
    }
}

/// 一种的图标（[`crate::view::ICONS`] 里的）。
pub fn icon(kind: &str) -> &'static str {
    match kind {
        "agent" => "bot",
        "command" => "circle-slash",
        "export" => "download",
        "preview" => "eye",
        "files" => "file-archive",
        "notify" | "notice" => "bell",
        "trigger" => "zap",
        "hosts" => "network",
        "reach" | "runner" => "container",
        "link" => "link",
        "mention" => "message-square",
        "shell" => "terminal",
        "page" => "book-open",
        "panel" => "panel-right",
        "connect" => "unplug",
        "secret" => "key-round",
        "forge" => "git-pull-request",
        "job" => "play",
        "step" => "list",
        "mcp" => "wrench",
        "skill" => "bookmark",
        "catalog" => "search",
        "context" => "book-open",
        _ => "package",
    }
}

/// 启用以后这一种能做什么（启用前的确认逐样列出来）。
pub fn does(kind: &str) -> &'static str {
    match kind {
        "command" => tr("添加命令，运行时可读取所选的内容。"),
        "export" => tr("可读取导出的对话。"),
        "preview" | "files" => tr("打开此类文件时读取其内容。"),
        "notify" => tr("可将通知内容发送到外部。"),
        "notice" => tr("可发送通知。"),
        "trigger" => tr("可启动定时任务。"),
        "hosts" => tr("可向主机列表添加主机，并决定其地址。"),
        "reach" => tr("可在主机上运行命令，以连接其他环境。"),
        "link" => tr("在终端和对话中识别链接，并决定打开的网址。"),
        "mention" => tr("可读取输入框中 @ 之后的内容。"),
        "shell" => tr("决定在此 shell 中运行命令的方式。"),
        "page" => tr("在窗口中显示其页面。"),
        "panel" => tr("可读取会话信息，在会话详情中显示内容。"),
        "connect" => tr("可读取连接的地址和密码，并建立连接。"),
        "secret" => tr("可读取密码库。"),
        "runner" => tr("可修改 AI 程序的启动命令。"),
        "forge" => tr("可使用您的账号读取和创建合并请求。"),
        "job" => tr("可在主机上运行定时任务的命令。"),
        "step" => tr("可在任务运行前后修改仓库、运行命令。"),
        "mcp" => tr("由 Kuai 启动的 AI 会话可调用其工具。"),
        "skill" => tr("AI 程序会按其中的说明工作。"),
        "catalog" => tr("可读取搜索词，并决定添加的技能和服务的来源。"),
        "context" => tr("在 AI 会话开头加入其提供的内容，可读取会话的目录。"),
        _ => "",
    }
}

/// 几样东西（种类、名字）照种类排成几行：`主机来源（Tailscale）：可向……`。一种一行，名字连着写。
pub fn points(offers: &[(&str, &str)]) -> Vec<String> {
    let mut kinds: Vec<&str> = Vec::new();
    for &(kind, _) in offers {
        if !kinds.contains(&kind) && !does(kind).is_empty() {
            kinds.push(kind);
        }
    }
    (kinds.into_iter())
        .map(|kind| {
            let names: Vec<&str> = (offers.iter())
                .filter(|(of, _)| *of == kind)
                .map(|(_, name)| *name)
                .collect();
            crate::tf!(
                "{kind}（{names}）：{does}",
                kind = label(kind),
                names = names.join(tr("、")),
                does = does(kind)
            )
        })
        .collect()
}

/// 文件 `name` 照后缀能由谁打开，和那个后缀：认的后缀最长的那些（`a.tar.gz` 归认 `tar.gz` 的，不归认 `gz`
/// 的）。没有认得的，后缀是空的。
///
/// 排在前面的先用：当目录打开的（压缩包）在预览前面，一种里后装的在前、随 Kuai 提供的最后。`offers` 是
/// kuaid 报的次序，正好倒过来。
pub fn openers<'a>(offers: &'a [Offer], name: &str) -> (String, Vec<&'a Offer>) {
    let name = name.to_lowercase();
    let (mut longest, mut found) = (String::new(), Vec::new());
    for offer in offers.iter().rev() {
        let hit = |end: &&String| {
            (name.strip_suffix(end.as_str()))
                .and_then(|rest| rest.strip_suffix('.'))
                .is_some_and(|stem| !stem.is_empty())
        };
        let ends = offer.what.extensions().iter().filter(hit);
        let Some(end) = ends.max_by_key(|end| end.len()) else {
            continue;
        };
        if end.len() > longest.len() {
            longest = end.clone();
            found.clear();
        }
        if end.len() == longest.len() {
            found.push(offer);
        }
    }
    found.sort_by_key(|offer| !matches!(offer.what, What::Files { .. }));
    (longest, found)
}

/// 文件 `name` 由谁打开：给那个后缀指定了的（`picks`：后缀 → `插件/编号`）用它，不然是 [`openers`] 里的
/// 第一个。
pub fn opener<'a>(
    offers: &'a [Offer],
    picks: &BTreeMap<String, String>,
    name: &str,
) -> Option<&'a Offer> {
    let (end, found) = openers(offers, name);
    let pick = picks.get(&end);
    (found.iter().copied())
        .find(|one| pick.is_some_and(|pick| one.key() == *pick))
        .or(found.first().copied())
}

/// 主机 `host` 上的文件 `name` 由谁打开，和 kuaid 同一个判断：[`What::Files`] 当目录打开，
/// [`What::Preview`] 问 `fs.preview`，没有的照普通文件。
pub fn opener_on(host: &str, name: &str) -> Option<Offer> {
    let client = Client::here();
    let mut offers = crate::program::offers(host);
    offers.retain(|offer| offer.fits(client));
    opener(&offers, &crate::program::openers(host), name).cloned()
}

/// 一个文件在这一端由谁打开（[`opener_on`]），还能换成谁（`plugin.opener.set`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedBy {
    /// `files` 当目录打开，`preview` 有预览，空的照普通文件
    pub kind: String,
    /// `插件/编号`
    pub key: String,
    /// 界面上写是哪个插件（[`Offer::by`]）：随 Kuai 提供的是空的
    pub plugin: String,
    /// 能当文字打开的也先给预览看
    pub first: bool,
    /// 认的是哪个后缀
    pub extension: String,
    /// 能打开它的几个，照先后；只有一个时没得换
    pub choices: Vec<OpenChoice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenChoice {
    /// `插件/编号`
    pub key: String,
    pub label: String,
}

pub fn opened_by(host: &str, path: &str) -> OpenedBy {
    let name = path.rsplit('/').next().unwrap_or(path);
    let client = Client::here();
    let mut offers = crate::program::offers(host);
    offers.retain(|offer| offer.fits(client));
    opened_by_of(&offers, &crate::program::openers(host), name)
}

fn opened_by_of(offers: &[Offer], picks: &BTreeMap<String, String>, name: &str) -> OpenedBy {
    let (extension, able) = openers(offers, name);
    let Some(offer) = opener(offers, picks, name) else {
        return OpenedBy::default();
    };
    OpenedBy {
        kind: offer.what.kind().to_string(),
        key: offer.key(),
        plugin: offer.by().to_string(),
        first: matches!(offer.what, What::Preview { first: true, .. }),
        extension,
        choices: (able.iter())
            .map(|one| OpenChoice {
                key: one.key(),
                label: crate::tf!(
                    "{name}（{plugin}）",
                    name = one.shown(),
                    plugin = match one.by() {
                        "" => tr("内置"),
                        plugin => plugin,
                    }
                ),
            })
            .collect(),
    }
}

/// 主机 `host` 上插件带来的全部，和指定由谁打开的：留着比变没变用。
pub fn kept(host: &str) -> (Vec<Offer>, BTreeMap<String, String>) {
    (crate::program::offers(host), crate::program::openers(host))
}

/// 主机 `host` 上哪些后缀的文件当目录打开：文件树照它画，不用一个个问 [`opened_by`]。
pub fn folders(host: &str) -> Vec<String> {
    let client = Client::here();
    let mut offers = crate::program::offers(host);
    offers.retain(|offer| offer.fits(client));
    folders_of(&offers, &crate::program::openers(host))
}

fn folders_of(offers: &[Offer], picks: &BTreeMap<String, String>) -> Vec<String> {
    let mut ends: Vec<String> = (offers.iter())
        .filter(|offer| matches!(offer.what, What::Files { .. }))
        .flat_map(|offer| offer.what.extensions().iter().cloned())
        .filter(|end| {
            let by = opener(offers, picks, &format!("x.{end}"));
            by.is_some_and(|by| matches!(by.what, What::Files { .. }))
        })
        .collect();
    ends.sort();
    ends.dedup();
    ends
}

/// 主机 `host`（它的标识）上的插件带来的 `kind` 这一种，这一端上有的。
pub fn of(host: &str, kind: &str) -> Vec<Offer> {
    let client = Client::here();
    (anywhere(host, kind).into_iter())
        .filter(|offer| offer.fits(client))
        .collect()
}

/// 同 [`of`]，不管这一端上有没有。
pub fn anywhere(host: &str, kind: &str) -> Vec<Offer> {
    (crate::program::offers(host).into_iter())
        .filter(|offer| offer.what.kind() == kind)
        .collect()
}

/// 装着、现在不能用的插件带来的一样东西：主机、任务还用着它的，照样写得出名字（[`name_of`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Idle {
    /// 哪一种（[`What::kind`]）
    pub kind: String,
    /// 「插件/编号」
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name_en: String,
}

/// 存在主机、预设、任务上的几种：插件停用以后还看得到。
const STORED: [&str; 6] = ["connect", "reach", "job", "step", "runner", "notify"];

impl Idle {
    pub fn of(offer: &Offer) -> Option<Idle> {
        let kind = offer.what.kind();
        (STORED.contains(&kind) && !offer.name.is_empty()).then(|| Idle {
            kind: kind.to_string(),
            key: offer.key(),
            name: offer.name.clone(),
            name_en: offer.name_en.clone(),
        })
    }
}

/// 主机 `host` 上的 `插件/编号` 叫什么。插件停用了的也有，没装的没有。
pub fn name_of(host: &str, kind: &str, key: &str) -> Option<String> {
    let known = (anywhere(host, kind).into_iter()).find(|one| one.key() == key);
    if let Some(offer) = known {
        return Some(offer.shown().to_string());
    }
    let one =
        (crate::program::idle(host).into_iter()).find(|one| one.kind == kind && one.key == key)?;
    Some(crate::i18n::either(&one.name, &one.name_en, key).to_string())
}

/// 同 [`Offer::by`]，手里只有 `插件/编号` 的（认出来的链接）：各台主机报的都是随 Kuai 提供的才不写。
pub fn by(key: &str) -> &str {
    match crate::program::shipped(key) {
        true => "",
        false => key.split('/').next().unwrap_or_default(),
    }
}

/// 命令能放的位置：会话、文件（终端、对话里认出来的路径也是）、仓库、提交、分支的菜单，对话里一条消息的菜单，
/// 网址的右键菜单，对话的输入框（打 `/`），快速打开。
pub const WHERES: [&str; 9] = [
    "session", "file", "repo", "commit", "branch", "message", "link", "input", "app",
];

/// 位置的名字。
pub fn where_label(place: &str) -> &str {
    match place {
        "session" => tr("会话"),
        "file" => tr("文件"),
        "repo" => tr("仓库"),
        "commit" => tr("提交"),
        "branch" => tr("分支"),
        "message" => tr("消息"),
        "link" => tr("网址"),
        "input" => tr("输入框"),
        "app" => tr("快速打开"),
        other => other,
    }
}

/// 主机 `host` 上插件带来的命令里，放在 `target`（[`WHERES`] 里的）这一处的。
pub fn commands(host: &str, target: &str) -> Vec<Offer> {
    (of(host, "command").into_iter())
        .filter(|offer| match &offer.what {
            What::Command { wheres, .. } => wheres.iter().any(|one| one == target),
            _ => false,
        })
        .collect()
}

/// 输入框里能打的一条插件命令。
#[derive(Debug, Clone, PartialEq)]
pub struct Slash {
    /// 不带 `/` 的名字
    pub name: String,
    pub offer: Offer,
}

/// 主机 `host` 上输入框里能打的插件命令，名字对得上 `query`（`/` 后面打的字）的，开头对上的在前。`own` 是程序
/// 自己的：撞名的归程序，不列。几个插件撞名的，先装的用这个名字，后面的写成 `插件:名字`。
pub fn slashes(host: &str, query: &str, own: &[crate::agent::Command]) -> Vec<Slash> {
    fits_slash(named(commands(host, "input"), own), query)
}

/// 要发的这句是不是一条插件命令：是哪条，和后面的字。不是的照常发给程序。
pub fn slashed(host: &str, text: &str, own: &[crate::agent::Command]) -> Option<(Slash, String)> {
    typed_slash(named(commands(host, "input"), own), text)
}

fn named(offers: Vec<Offer>, own: &[crate::agent::Command]) -> Vec<Slash> {
    let mut all: Vec<Slash> = Vec::new();
    for offer in offers {
        let What::Command { slash, .. } = &offer.what else {
            continue;
        };
        let mut name = slash.clone();
        if (own.iter()).any(|one| one.name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        if (all.iter()).any(|one| one.name.eq_ignore_ascii_case(&name)) {
            name = format!("{}:{name}", offer.plugin);
        }
        all.push(Slash { name, offer });
    }
    all
}

fn fits_slash(all: Vec<Slash>, query: &str) -> Vec<Slash> {
    let query = query.to_lowercase();
    let mut found: Vec<(usize, Slash)> = (all.into_iter())
        .filter_map(|one| Some((one.name.to_lowercase().find(&query)?.min(1), one)))
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, one)| one).collect()
}

fn typed_slash(all: Vec<Slash>, text: &str) -> Option<(Slash, String)> {
    let line = text.trim_start().strip_prefix('/')?;
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let found = (all.into_iter()).find(|one| one.name.eq_ignore_ascii_case(name))?;
    Some((found, rest.trim().to_string()))
}

/// 主机 `host` 上有插件能预览这个文件（照扩展名）：打开它时问 `fs.preview`，不当二进制文件。
pub fn previewable(host: &str, name: &str) -> bool {
    opener_on(host, name).is_some_and(|offer| matches!(offer.what, What::Preview { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(id: &str, what: What) -> Offer {
        Offer {
            plugin: "p".into(),
            id: id.into(),
            what,
            ..Offer::default()
        }
    }

    /// 同一个名字，有的主机上是随 Kuai 提供的、有的是另装的：分不清是哪台的，写上。
    #[test]
    fn 随_kuai_提供的不写是哪个插件() {
        let hosted = |host: &str, builtin: bool| {
            let offers = vec![Offer {
                builtin,
                ..offer(
                    "add",
                    What::Command {
                        wheres: Vec::new(),
                        slash: String::new(),
                    },
                )
            }];
            assert_eq!(offers[0].by(), if builtin { "" } else { "p" });
            let hosted = crate::program::Hosted {
                offers: (offers.into_iter())
                    .map(|one| Offer {
                        plugin: "随带".into(),
                        ..one
                    })
                    .collect(),
                ..Default::default()
            };
            crate::program::hosted(host, &hosted);
        };
        assert_eq!(by("随带/add"), "随带", "没有主机报过");
        hosted("随带的主机", true);
        assert_eq!(by("随带/add"), "");
        assert_eq!(by("随带/other"), "随带");
        hosted("另装的主机", false);
        assert_eq!(by("随带/add"), "随带");
    }

    #[test]
    fn 握手报的名字认得出是哪一端() {
        for client in Client::ALL {
            assert_eq!(
                Client::of(&format!("{}/2.0.0", client.name())),
                Some(client)
            );
        }
        assert_eq!(Client::of(""), None);
        assert_eq!(Client::of("probe"), None);
        assert_eq!(Client::of(&Client::hello()), Some(Client::Desktop));
    }

    #[test]
    fn 输入框里的命令_撞名的归程序_插件之间的写上插件名() {
        let input = |plugin: &str, slash: &str| Offer {
            plugin: plugin.into(),
            ..offer(
                slash,
                What::Command {
                    wheres: vec!["input".into()],
                    slash: slash.into(),
                },
            )
        };
        let own = [crate::agent::Command {
            name: "Compact".into(),
            ..Default::default()
        }];
        let offers = vec![
            input("a", "compact"),
            input("a", "auto-do"),
            input("a", "todo"),
            input("b", "todo"),
        ];
        let all = named(offers, &own);
        let names =
            |found: Vec<Slash>| -> Vec<String> { found.into_iter().map(|one| one.name).collect() };
        assert_eq!(names(all.clone()), ["auto-do", "todo", "b:todo"]);
        assert_eq!(
            names(fits_slash(all.clone(), "TO")),
            ["todo", "auto-do", "b:todo"]
        );
        let typed = |text: &str| {
            typed_slash(all.clone(), text).map(|(one, rest)| (one.offer.plugin, one.name, rest))
        };
        let is = |plugin: &str, name: &str, rest: &str| {
            Some((plugin.to_string(), name.to_string(), rest.to_string()))
        };
        assert_eq!(typed("/todo 买菜\n和米 "), is("a", "todo", "买菜\n和米"));
        assert_eq!(typed("/b:todo"), is("b", "b:todo", ""));
        for text in ["todo", "/tod", "/compact", "看 /todo", "/"] {
            assert_eq!(typed(text), None, "{text}");
        }
    }

    #[test]
    fn 一样东西写成_json_不认得的种类也读得进来() {
        let command = offer(
            "link",
            What::Command {
                wheres: vec!["file".into()],
                slash: String::new(),
            },
        );
        let text = serde_json::to_value(&command).unwrap();
        assert_eq!(
            text,
            serde_json::json!({
                "plugin": "p", "id": "link", "kind": "command", "where": ["file"]
            })
        );
        assert_eq!(serde_json::from_value::<Offer>(text).unwrap(), command);
        let later = serde_json::json!({
            "plugin": "p", "id": "x", "kind": "later", "clients": ["web"], "more": 1
        });
        let read: Offer = serde_json::from_value(later).unwrap();
        assert_eq!((read.what.kind(), read.fits(Client::Cli)), ("", false));
    }

    #[test]
    fn 由谁打开_最长的后缀_指定的_后装的_当目录打开的在预览前面() {
        let ends =
            |list: &[&str]| -> Vec<String> { list.iter().map(|one| one.to_string()).collect() };
        let files = |list: &[&str]| What::Files {
            extensions: ends(list),
        };
        let preview = |list: &[&str]| What::Preview {
            extensions: ends(list),
            first: false,
        };
        // 编进来的在前，另装的照装的先后
        let all = [
            offer("own", preview(&["docx", "gz"])),
            offer("zip", files(&["gz", "tar.gz", "docx"])),
            offer("doc", preview(&["docx"])),
            offer("log", preview(&["gz"])),
        ];
        let able = |name: &str| -> (String, Vec<&str>) {
            let (end, found) = openers(&all, name);
            (end, found.iter().map(|one| one.id.as_str()).collect())
        };
        assert_eq!(able("x.docx"), ("docx".into(), vec!["zip", "doc", "own"]));
        assert_eq!(able("X.GZ"), ("gz".into(), vec!["zip", "log", "own"]));
        assert_eq!(able("x.tar.gz"), ("tar.gz".into(), vec!["zip"]));
        for name in ["x.txt", ".gz", "xgz"] {
            assert_eq!(able(name), (String::new(), Vec::new()));
        }

        let picks = [("docx", "p/own"), ("gz", "p/log"), ("tar.gz", "p/gone")]
            .map(|(end, pick)| (end.to_string(), pick.to_string()))
            .into();
        let by = |name: &str| opener(&all, &picks, name).map(|one| one.id.as_str());
        assert_eq!(by("x.docx"), Some("own"));
        assert_eq!(by("x.gz"), Some("log"));
        // 指定的不在了的照先后；给短的后缀指定的，不抢长的
        assert_eq!(by("x.tar.gz"), Some("zip"));
        assert_eq!(by("x.txt"), None);

        // 各端画的：能换的几个照先后，指定了预览的不再当目录
        let opened = opened_by_of(&all, &picks, "x.docx");
        assert_eq!(
            (opened.kind.as_str(), opened.key.as_str()),
            ("preview", "p/own")
        );
        let keys: Vec<_> = opened.choices.iter().map(|one| one.key.as_str()).collect();
        assert_eq!(keys, ["p/zip", "p/doc", "p/own"]);
        assert_eq!(folders_of(&all, &picks), ["tar.gz"]);
        assert_eq!(folders_of(&all, &BTreeMap::new()), ["docx", "gz", "tar.gz"]);
        assert_eq!(opened_by_of(&all, &picks, "x.txt"), OpenedBy::default());
    }

    #[test]
    fn 先给预览看的_写在清单里() {
        let own = |first| {
            offer(
                "nb",
                What::Preview {
                    extensions: vec!["ipynb".into()],
                    first,
                },
            )
        };
        assert!(opened_by_of(&[own(true)], &BTreeMap::new(), "a/b.ipynb").first);
        assert!(!opened_by_of(&[own(false)], &BTreeMap::new(), "b.ipynb").first);
        let text = serde_json::to_value(own(false)).unwrap();
        assert!(text.get("first").is_none());
    }

    #[test]
    fn 确认时一种一行_名字连着写() {
        let all = [("hosts", "a"), ("notify", "b"), ("hosts", "c"), ("", "d")];
        assert_eq!(
            points(&all),
            [
                "主机来源（a、c）：可向主机列表添加主机，并决定其地址。",
                "通知渠道（b）：可将通知内容发送到外部。",
            ]
        );
    }
}
