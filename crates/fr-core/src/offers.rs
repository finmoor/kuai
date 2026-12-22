//! 插件带来的东西：一个列表，按种类分（命令、文件系统、主机来源……）。kuaid 照能用的插件算，随
//! [`crate::program::Hosted`] 推给各端，各端按种类取自己要的（[`of`]）。
//!
//! 加一种：清单里加一节（`fr-plugin` 的 `manifest.rs`），这里的 [`What`] 加一个变体。各种的名字、启用前
//! 怎么说（[`label`]、[`does`]）已经写全了，没接上的也在里面。

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

use crate::form::Field;
use crate::i18n::tr;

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
    #[serde(flatten)]
    pub what: What,
}

/// 是哪一种，和这一种自己的几样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum What {
    /// 菜单里的命令
    Command {
        /// 对哪种对象：`session`、`file`、`repo`
        #[serde(default, rename = "where")]
        wheres: Vec<String>,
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
    /// 主机来源
    Hosts {},
    /// 接入方式：不经 ssh 连主机
    Reach {},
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
            What::Hosts {} => "hosts",
            What::Reach {} => "reach",
            What::Link { .. } => "link",
            What::Mention {} => "mention",
            What::Unknown => "",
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

    /// 这一端上有没有。
    pub fn fits(&self, client: Client) -> bool {
        self.clients.is_empty() || self.clients.contains(&client)
    }
}

/// 种类给人看的名字；不认得的写编号。
pub fn label(kind: &str) -> &str {
    match kind {
        "command" => tr("命令"),
        "export" => tr("导出格式"),
        "preview" => tr("文件预览"),
        "files" => tr("压缩包"),
        "notify" => tr("通知渠道"),
        "notice" => tr("通知类型"),
        "trigger" => tr("触发器"),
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
        other => other,
    }
}

/// 启用以后这一种能做什么（启用前的确认逐样列出来）。
pub fn does(kind: &str) -> &'static str {
    match kind {
        "command" => tr("在菜单中添加命令，点击后运行。"),
        "export" => tr("可读取导出的对话。"),
        "preview" | "files" => tr("打开此类文件时读取其内容。"),
        "notify" => tr("可将通知内容发送到外部。"),
        "notice" => tr("可发送通知。"),
        "trigger" => tr("可启动定时任务。"),
        "hosts" => tr("可向 SSH 主机列表添加主机，并决定其地址。"),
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
        _ => "",
    }
}

/// 几样东西照种类排成几行：`主机来源（Tailscale）：可向……`。一种一行，名字连着写。
pub fn points(offers: &[Offer]) -> Vec<String> {
    let mut kinds: Vec<&str> = Vec::new();
    for offer in offers {
        let kind = offer.what.kind();
        if !kinds.contains(&kind) && !does(kind).is_empty() {
            kinds.push(kind);
        }
    }
    (kinds.into_iter())
        .map(|kind| {
            let names: Vec<&str> = (offers.iter())
                .filter(|offer| offer.what.kind() == kind)
                .map(Offer::shown)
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

/// 文件 `name` 照后缀归哪一样：认的后缀最长的那个（`a.tar.gz` 归认 `tar.gz` 的，不归认 `gz` 的）。
/// `offers` 里是哪一种由调用的人先挑好。
pub fn by_suffix<'a>(offers: impl Iterator<Item = &'a Offer>, name: &str) -> Option<&'a Offer> {
    let name = name.to_lowercase();
    let mut best: Option<(usize, &Offer)> = None;
    for offer in offers {
        let (What::Preview { extensions } | What::Files { extensions }) = &offer.what else {
            continue;
        };
        for end in extensions {
            let hit = (name.strip_suffix(end.as_str()))
                .and_then(|rest| rest.strip_suffix('.'))
                .is_some_and(|stem| !stem.is_empty());
            // 一样长的先列的算
            if hit && best.is_none_or(|(len, _)| end.len() > len) {
                best = Some((end.len(), offer));
            }
        }
    }
    best.map(|(_, offer)| offer)
}

/// 主机 `host`（它的标识）上的插件带来的 `kind` 这一种，这一端上有的。
pub fn of(host: &str, kind: &str) -> Vec<Offer> {
    let client = Client::here();
    (crate::program::offers(host).into_iter())
        .filter(|offer| offer.what.kind() == kind && offer.fits(client))
        .collect()
}

/// 主机 `host` 上插件带来的命令里，对 `target`（`session`、`file`、`repo`）这种对象的。
pub fn commands(host: &str, target: &str) -> Vec<Offer> {
    (of(host, "command").into_iter())
        .filter(|offer| match &offer.what {
            What::Command { wheres } => wheres.iter().any(|one| one == target),
            _ => false,
        })
        .collect()
}

/// 主机 `host` 上有插件能预览这个文件（照扩展名）：打开它时问 `fs.preview`，不当二进制文件。
pub fn previewable(host: &str, name: &str) -> bool {
    by_suffix(of(host, "preview").iter(), name).is_some()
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
    fn 一样东西写成_json_不认得的种类也读得进来() {
        let command = offer(
            "link",
            What::Command {
                wheres: vec!["file".into()],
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
    fn 照后缀认_最长的算_只有后缀的不算() {
        let ends = |list: &[&str]| What::Files {
            extensions: list.iter().map(|one| one.to_string()).collect(),
        };
        let all = [offer("gz", ends(&["gz"])), offer("tar", ends(&["tar.gz"]))];
        let found = |name: &str| by_suffix(all.iter(), name).map(|one| one.id.as_str());
        assert_eq!(found("a.tar.gz"), Some("tar"));
        assert_eq!(found("A.GZ"), Some("gz"));
        assert_eq!(found(".gz"), None);
        assert_eq!(found("agz"), None);
    }

    #[test]
    fn 确认时一种一行_名字连着写() {
        let all = [
            offer("a", What::Hosts {}),
            offer("b", What::Notify {}),
            offer("c", What::Hosts {}),
            offer("d", What::Unknown),
        ];
        assert_eq!(
            points(&all),
            [
                "主机来源（a、c）：可向 SSH 主机列表添加主机，并决定其地址。",
                "通知渠道（b）：可将通知内容发送到外部。",
            ]
        );
    }
}
