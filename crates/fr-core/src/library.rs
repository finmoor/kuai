//! 插件库：官方插件的目录（`plugin.store.*`）。目录是仓库里的 `plugins/index.json`，由 `kuai plugin index`
//! 照各插件的清单和更新记录生成；主机一天读一次（kuaid 的 `native/library.rs`）。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 目录在仓库里的位置
pub const INDEX: &str = "plugins/index.json";
/// 收的插件在仓库的哪个目录里，一个一个目录
pub const PLUGINS: &str = "plugins/extra";
/// 从哪个分支读
pub const BRANCH: &str = "main";
/// 在哪个仓库里
pub const REPO: &str = "https://github.com/finmoor/kuai";

pub mod method {
    /// 目录（[`ListAsk`](super::ListAsk)），回 [`Listing`](super::Listing)
    pub const LIST: &str = "plugin.store.list";
    /// 一个插件的介绍（[`ShowAsk`](super::ShowAsk)），回 [`Intro`](super::Intro)
    pub const SHOW: &str = "plugin.store.show";
}

/// `plugins/index.json`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub plugins: Vec<Item>,
}

/// 目录里的一项：没装的时候也要给人看的，都从清单里来。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub name: String,
    pub version: String,
    pub about: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about_en: String,
    /// 清单的协议版本：和主机的对不上就装不了
    pub protocol: u32,
    pub offers: Vec<Given>,
    /// 只能用在这几种系统的主机上；空的是都能
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub os: Vec<String>,
    /// 只在这几端上有；空的是都有
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    /// 要先装什么
    #[serde(skip_serializing_if = "String::is_empty")]
    pub needs: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub needs_en: String,
    /// 作者声明会用到什么；没声明是 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uses: Option<crate::uses::Uses>,
    /// 订阅了哪几类事
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    /// 启用后一直跑着
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resident: bool,
    /// 只声明了几样，没有代码要运行
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub declared: bool,
    /// 在仓库里的哪个目录
    pub path: String,
    /// 目录内容的摘要，照 git 里存的算：装下来的要对得上
    pub digest: String,
    /// 这一版哪天出的（`2026-12-22`）
    pub updated: String,
}

/// 它带来的一样。做 AI 程序的，种类是 `agent`，名字是那家程序的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Given {
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name_en: String,
}

/// 系统给人看的名字。
pub fn os_name(id: &str) -> &str {
    match id {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    }
}

impl Given {
    pub fn shown(&self) -> &str {
        crate::i18n::either(&self.name, &self.name_en, &self.kind)
    }
}

impl Item {
    pub fn about(&self) -> &str {
        crate::i18n::either(&self.about, &self.about_en, "")
    }

    pub fn needs(&self) -> &str {
        crate::i18n::either(&self.needs, &self.needs_en, "")
    }

    /// 带来的各种，一种一次。
    pub fn kinds(&self) -> Vec<&str> {
        let mut kinds: Vec<&str> = Vec::new();
        for one in &self.offers {
            if !kinds.contains(&one.kind.as_str()) {
                kinds.push(&one.kind);
            }
        }
        kinds
    }

    /// 搜索 `query`：空格隔开的每个词都要在名字、介绍、它带来的东西里。
    pub fn matches(&self, query: &str) -> bool {
        let mut text = [&self.name, &self.about, &self.about_en]
            .map(|text| text.as_str())
            .join("\n");
        for one in &self.offers {
            for part in [
                &one.kind,
                crate::offers::label(&one.kind),
                &one.name,
                &one.name_en,
            ] {
                text.push('\n');
                text.push_str(part);
            }
        }
        let text = text.to_lowercase();
        (query.to_lowercase().split_whitespace()).all(|word| text.contains(word))
    }

    /// 给人看的系统；都能用的是空的。
    pub fn os_shown(&self) -> String {
        let names: Vec<&str> = self.os.iter().map(|id| os_name(id)).collect();
        names.join(tr("、"))
    }

    /// 给人看的各端；都有的是空的。
    pub fn clients_shown(&self) -> String {
        let names: Vec<&str> = (self.clients.iter())
            .map(|id| match id.as_str() {
                "desktop" => tr("电脑"),
                "web" => tr("网页"),
                "mobile" => tr("手机"),
                "cli" => tr("命令行"),
                other => other,
            })
            .collect();
        names.join(tr("、"))
    }
}

/// `plugin.store.list`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListAsk {
    /// 照它筛（[`Item::matches`]）；空的是全部
    pub query: String,
    /// 现在就去读一遍；不然一天读一次
    pub refresh: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listing {
    pub plugins: Vec<Listed>,
    /// 从哪个仓库读的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// 内容是什么时候读的（1970 年以来的毫秒数）；0 是还没读成过
    pub fetched: u64,
    /// 刚才没读成的原因：`plugins` 是上次的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listed {
    #[serde(flatten)]
    pub item: Item,
    /// 这台主机装不了的原因；能装的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocked: String,
    /// 声明会运行、这台主机上没有的程序
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Listed {
    /// 启用以后能做什么：没装时给人看的，和启用前的确认说的一样。
    pub fn points(&self) -> Vec<String> {
        crate::plugins::Grants::from(self).points()
    }
}

/// `plugin.store.show`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowAsk {
    pub name: String,
}

/// 一个插件的介绍。不在插件库里、装着的，读装着的那一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Intro {
    /// `README.md`（Markdown）；没有的是空的，只有目录里那一句
    pub readme: String,
    /// 更新记录，新的在前
    pub changes: Vec<Release>,
}

/// `CHANGELOG.md` 里的一版。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub version: String,
    pub date: String,
    /// 一条一行，可以有 Markdown 的写法
    pub items: Vec<String>,
}

/// 读 `CHANGELOG.md`：一版一节 `## 1.0.0 · 2026-12-22`，下面一条一行 `- …`，缩进的接着上一条。
pub fn changes(text: &str) -> Vec<Release> {
    let mut all: Vec<Release> = Vec::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            let (version, date) = head.split_once('·').unwrap_or((head, ""));
            all.push(Release {
                version: version.trim().to_string(),
                date: date.trim().to_string(),
                items: Vec::new(),
            });
            continue;
        }
        let Some(release) = all.last_mut() else {
            continue;
        };
        if let Some(item) = line.strip_prefix("- ") {
            release.items.push(item.trim().to_string());
        } else if let Some(item) = release.items.last_mut()
            && line.starts_with(' ')
            && !line.trim().is_empty()
        {
            item.push(' ');
            item.push_str(line.trim());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 更新记录_一版一节_缩进的接着上一条() {
        let text = "# 更新记录\n\n## 1.1.0 · 2026-12-23\n\n- 一\n  接着\n- 二\n\n## 1.0.0 · 2026-12-22\r\n\r\n- 首个版本\r\n";
        let all = changes(text);
        let shown: Vec<String> = (all.iter())
            .map(|one| format!("{} {} {}", one.version, one.date, one.items.join("|")))
            .collect();
        assert_eq!(
            shown,
            ["1.1.0 2026-12-23 一 接着|二", "1.0.0 2026-12-22 首个版本"]
        );
        assert!(changes("没有版本\n- 不算\n").is_empty());
    }

    #[test]
    fn 搜索_每个词都要有_种类的名字也算() {
        let item = Item {
            name: "ntfy".into(),
            about: "通过 ntfy 发送通知".into(),
            about_en: "Sends notifications through ntfy".into(),
            offers: vec![Given {
                kind: "notify".into(),
                name: "ntfy".into(),
                name_en: String::new(),
            }],
            ..Item::default()
        };
        for query in ["", " ", "NTFY", "通知渠道", "发送 ntfy", "sends notify"] {
            assert!(item.matches(query), "{query}");
        }
        assert!(!item.matches("ntfy 数据库"));
    }

    #[test]
    fn 目录里多写的字段不认_照样读() {
        let text = r#"{"plugins":[{"name":"a","later":{"x":1},"offers":[{"kind":"widget","name":"小组件","size":2}]}]}"#;
        let index: Index = serde_json::from_str(text).unwrap();
        assert_eq!(index.plugins[0].kinds(), ["widget"]);
        assert_eq!(index.plugins[0].protocol, 0);
    }
}
