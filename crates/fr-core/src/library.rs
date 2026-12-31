//! 插件库：各个插件源里的插件（`plugin.store.*`；名单是 [`crate::source`]）。一个插件源是一个 git 仓库，它的
//! `plugins` 目录里一个目录一个插件。官方的内置，别的由用户添加；主机一天读一次（kuaid 的 `native/library.rs`）。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

/// 插件在仓库的哪个目录里
pub const PLUGINS: &str = "plugins";
/// 各个插件的配图在仓库的哪个目录里，一个插件一个子目录（见 `plugins/docs/shots.md`）。不放进插件自己的目录：
/// 那里的内容一变，装着的都会提示有新版
pub const SHOTS: &str = "shots";
/// 一个插件最多几张配图
pub const SHOTS_MAX: usize = 8;
/// 一张配图最多几个字节
pub const SHOT_BYTES: u64 = 2 * 1024 * 1024;
/// 一张配图的宽、高最多几个像素：再大的，小小一个文件就能让各端占掉很多内存
pub const SHOT_SIDE: u32 = 4096;
/// 官方的插件源
pub const OFFICIAL: &str = "https://github.com/finmoor/kuai-plugins-official";

pub mod method {
    /// 各个源里的插件（[`ListAsk`](super::ListAsk)），回 [`Listing`](super::Listing)
    pub const LIST: &str = "plugin.store.list";
    /// 一个插件的介绍（[`ShowAsk`](super::ShowAsk)），回 [`Intro`](super::Intro)
    pub const SHOW: &str = "plugin.store.show";
    /// 一张配图（[`ShotAsk`](super::ShotAsk)），回 [`ShotInfo`](super::ShotInfo)，图的内容跟在回答后面。
    /// 主机头一次用到才去取，之后存着。能力 [`CAP_PLUGIN_SHOTS`](crate::protocol::CAP_PLUGIN_SHOTS)
    pub const SHOT: &str = "plugin.store.shot";
}

/// 一个插件源。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Origin {
    /// git 地址，或主机上的目录
    pub url: String,
    /// 内置的那一个
    pub official: bool,
    /// 有几个插件
    pub count: u32,
    /// 内容是什么时候读的（1970 年以来的毫秒数）；0 是还没读成过
    pub fetched: u64,
    /// 刚才没读成的原因：内容是上次的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Origin {
    pub fn label(&self) -> String {
        label(&self.url, self.official)
    }

    /// 没读成的写成一句，`when` 是手上的内容是什么时候读的。读成了是空的。
    pub fn trouble(&self, when: &str) -> String {
        let err = self.error.as_str();
        match (err.is_empty(), self.fetched) {
            (true, _) => String::new(),
            (_, 0) => tf!("读取失败：{err}", err),
            _ => crate::task_text::fit_host(
                tf!("更新失败：{err}。以下为 {time} 的内容。", err, time = when),
                when,
            ),
        }
    }

    /// 移除它之前先说的：从它装的那些以后怎样。没有装着的是 None，不用先问。
    pub fn removal(&self, installed: &crate::plugins::Plugins) -> Option<String> {
        let ours = key(&self.url);
        let left: Vec<&str> = (installed.plugins.iter())
            .filter(|plugin| plugin.store && key(&plugin.source) == ours)
            .map(|plugin| plugin.name.as_str())
            .collect();
        (!left.is_empty()).then(|| {
            tf!(
                "从该来源安装的 {count} 个插件继续可用，不再更新：{names}。",
                count = left.len(),
                names = left.join(tr("、")).as_str()
            )
        })
    }
}

/// 插件源给人看的名字，照地址算：仓库自己起的不作数，免得冒充。
pub fn label(url: &str, official: bool) -> String {
    if official {
        return tr("Kuai 官方").to_string();
    }
    match crate::hosting::web(url) {
        Some(web) if web.host == GITHUB => format!("{}/{}", web.owner, web.name),
        Some(web) => format!("{}/{}/{}", web.host, web.owner, web.name),
        None => tail(url),
    }
}

/// 文件夹的名称：最后一段；叫 `skills` 的看不出是谁的，带上一段。
pub fn folder(path: &str) -> String {
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|one| !one.is_empty())
        .collect();
    match parts.as_slice() {
        [.., parent, name @ "skills"] if !parent.ends_with(':') => format!("{parent}/{name}"),
        [.., name] => (*name).to_string(),
        [] => path.to_string(),
    }
}

/// 本机目录：长的只留最后两段。
fn tail(path: &str) -> String {
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|one| !one.is_empty())
        .collect();
    match parts.as_slice() {
        [_, _, .., parent, name] => format!("…/{parent}/{name}"),
        _ => path.to_string(),
    }
}

/// 指名一个插件源时写的：和名字一样，本机目录的写全。
pub fn spelled(url: &str) -> String {
    match crate::hosting::web(url) {
        Some(_) => label(url, false),
        None => url.to_string(),
    }
}

const GITHUB: &str = "github.com";

/// 一个仓库一个键：`https`、`ssh` 的，带不带 `.git` 的都一样。
pub fn key(url: &str) -> String {
    match crate::hosting::web(url) {
        // GitHub 的不分大小写
        Some(web) if web.host == GITHUB => label(url, false).to_lowercase(),
        Some(_) => label(url, false),
        None => {
            let url = url.trim().replace('\\', "/");
            let url = url.trim_end_matches('/');
            url.strip_suffix(".git").unwrap_or(url).to_string()
        }
    }
}

/// 两处写的是同一个来源；`owner/repo` 和它的完整地址一样。
pub fn same(a: &str, b: &str) -> bool {
    key(&address(a)) == key(&address(b))
}

/// 用户写的地址：`owner/repo` 是 GitHub 上的，别的原样。
pub fn address(text: &str) -> String {
    let text = text.trim();
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && (part.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    match text.split_once('/') {
        Some((owner, name)) if plain(owner) && plain(name) => format!("https://{GITHUB}/{text}"),
        _ => text.to_string(),
    }
}

/// 没说是哪个源的 `name` 用 `found`（有它的几个源）里的哪一个：官方的优先，只有一个的就是它，几个都有的
/// 要说清楚。一个也没有是 None。
pub fn choose<'a>(name: &str, found: &[&'a Origin]) -> Result<Option<&'a Origin>, String> {
    if let Some(one) = (found.iter().find(|one| one.official)).or(match found {
        [only] => Some(only),
        _ => None,
    }) {
        return Ok(Some(one));
    }
    match found.is_empty() {
        true => Ok(None),
        false => {
            let sources: Vec<String> = found.iter().map(|one| spelled(&one.url)).collect();
            let sources = sources.join(tr("、"));
            Err(tf!(
                "多个来源中有「{name}」，请指定来源：{sources}",
                name,
                sources
            ))
        }
    }
}

/// 插件库里的一个插件：没装的时候也要给人看的，都从清单里来。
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
    /// 要给它的权限
    #[serde(skip_serializing_if = "crate::uses::Grant::is_none")]
    pub grant: crate::uses::Grant,
    /// 订阅了哪几类事
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    /// 启用后一直跑着
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resident: bool,
    /// 只声明了几样，没有代码要运行
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub declared: bool,
    /// 它写的几种 shell：启用前写明会运行什么
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shells: Vec<crate::shell::Def>,
    /// 在仓库里的哪个目录
    pub path: String,
    /// 这个目录在 git 里的编号：内容变了它就变
    pub tree: String,
    /// 这一版哪天出的（`2026-12-22`）；没写更新记录的是空的
    pub updated: String,
    /// 配图，头一张当封面。没有的、旧版主机给的是空的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<Shot>,
}

/// 一张配图：图和一句说明，两种语言各一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    /// 中文界面的
    #[serde(flatten)]
    pub image: Picture,
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text_en: String,
    /// 别的语言的；没有的用中文的那张
    #[serde(skip_serializing_if = "Option::is_none")]
    pub en: Option<Picture>,
}

/// 哪一张图。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    /// 内容在 git 里的编号：同一个编号一直是同一张图，各端照它存
    pub id: String,
    /// `image/png`、`image/jpeg`、`image/webp`
    pub mime: String,
    /// 索引里写的宽高，画之前留地方用；没写的是 0
    #[serde(skip_serializing_if = "is_zero")]
    pub width: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub height: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Shot {
    pub fn text(&self) -> &str {
        crate::i18n::either(&self.text, &self.text_en, "")
    }

    /// 照现在的语言用哪一张。
    pub fn picture(&self) -> &Picture {
        match &self.en {
            Some(en) if !crate::i18n::lang().is_chinese() => en,
            _ => &self.image,
        }
    }

    /// 两种语言的各张图。
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        [&self.image].into_iter().chain(&self.en)
    }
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
    /// 只要主机上存着的，旧了也不去读：马上就回
    pub kept: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listing {
    /// 官方的在前，别的照添加的先后；几个源里同名的都列
    pub plugins: Vec<Listed>,
    /// 各个插件源，先后同上
    pub sources: Vec<Origin>,
    /// 官方源里没有同名插件的配图：只随 Kuai 提供的那几个插件的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spare: Vec<Spare>,
}

/// 见 [`Listing::spare`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spare {
    pub name: String,
    /// 在哪个插件源里（地址）
    pub source: String,
    pub shots: Vec<Shot>,
}

impl Listing {
    /// 哪个源里的 `name`；`source` 空着的照 [`choose`] 选。没有是 None。
    pub fn pick(&self, source: &str, name: &str) -> Result<Option<&Listed>, String> {
        let named: Vec<&Listed> = (self.plugins.iter())
            .filter(|one| one.item.name == name)
            .collect();
        let at = |url: &str| (named.iter().find(|one| one.source == url)).copied();
        if !source.is_empty() {
            return Ok(self.origin(source).and_then(|one| at(&one.url)));
        }
        let found: Vec<&Origin> = (self.sources.iter())
            .filter(|one| at(&one.url).is_some())
            .collect();
        Ok(choose(name, &found)?.and_then(|one| at(&one.url)))
    }

    /// 和上次的 `last` 比，有没有哪个源换了内容、多了少了：装着的有没有新版，主机照新的又看过了。
    pub fn moved(&self, last: Option<&Listing>) -> bool {
        let read = |one: &Listing| -> Vec<(String, u64)> {
            (one.sources.iter())
                .map(|one| (one.url.clone(), one.fetched))
                .collect()
        };
        last.is_none_or(|last| read(last) != read(self))
    }

    /// 这一次没问成主机：手上的都不是新的。
    pub fn fail(&mut self, err: &str) {
        if self.sources.is_empty() {
            self.sources.push(Origin {
                url: OFFICIAL.to_string(),
                official: true,
                ..Origin::default()
            });
        }
        for one in &mut self.sources {
            one.error = err.to_string();
        }
    }

    /// 用户说的是哪个源：地址，或给人看的名字。
    pub fn origin(&self, text: &str) -> Option<&Origin> {
        let ours = key(&address(text));
        (self.sources.iter()).find(|one| key(&one.url) == ours || one.label() == text.trim())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listed {
    #[serde(flatten)]
    pub item: Item,
    /// 哪个插件源里的（[`Origin::url`]）
    pub source: String,
    /// 是官方的那个源
    pub official: bool,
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
#[serde(default)]
pub struct ShowAsk {
    pub name: String,
    /// 哪个源里的（[`Origin::url`]）；空的照 [`choose`] 选
    pub source: String,
}

/// `plugin.store.shot`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotAsk {
    /// 哪个源里的（[`Origin::url`]）
    pub source: String,
    /// [`Picture::id`]：这个源现在列着的才给
    pub id: String,
}

/// 一张配图是什么：照内容认的，不是索引里写的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotInfo {
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

impl ShotInfo {
    pub fn too_big() -> String {
        tf!("图片超过 {size} MB", size = SHOT_BYTES / (1024 * 1024))
    }

    /// `bytes` 当配图合不合用：是 `mime` 那一种，没有太大。不合用的回原因。
    pub fn check(bytes: &[u8], mime: &str) -> Result<ShotInfo, String> {
        if bytes.len() as u64 > SHOT_BYTES {
            return Err(ShotInfo::too_big());
        }
        let seen = crate::picture::look(bytes).ok_or_else(|| tr("不支持的图片格式").to_string())?;
        if seen.mime != mime {
            return Err(tr("图片内容与扩展名不符").to_string());
        }
        if seen.width.max(seen.height) > SHOT_SIDE {
            return Err(tf!("图片的宽或高超过 {side} 像素", side = SHOT_SIDE));
        }
        Ok(ShotInfo {
            mime: mime.to_string(),
            width: seen.width,
            height: seen.height,
        })
    }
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
    fn 配图照语言挑_英文没有的用中文的() {
        use crate::i18n::{Lang, scoped};
        let shot: Shot = serde_json::from_str(
            r#"{"id":"a","mime":"image/png","width":4,"height":3,"text":"列表","text_en":"List",
                "en":{"id":"b","mime":"image/webp"}}"#,
        )
        .unwrap();
        let bare = Shot {
            text_en: String::new(),
            en: None,
            ..shot.clone()
        };
        let seen = |lang, shot: &Shot| {
            let _lang = scoped(Some(lang));
            (shot.picture().id.clone(), shot.text().to_string())
        };
        let want = |id: &str, text: &str| (id.to_string(), text.to_string());
        assert_eq!(seen(Lang::Zh, &shot), want("a", "列表"));
        assert_eq!(seen(Lang::ZhHant, &shot), want("a", "列表"));
        assert_eq!(seen(Lang::Ja, &shot), want("b", "List"));
        assert_eq!(seen(Lang::En, &bare), want("a", "列表"));
        assert_eq!((shot.image.width, shot.pictures().count()), (4, 2));
        // 没有图的，各端收到的和以前一样
        let plain = serde_json::to_value(Item::default()).unwrap();
        assert!(plain.get("shots").is_none());
    }

    #[test]
    fn 配图_种类和扩展名要一样_太大的不要() {
        let png = |side: u32| {
            let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            out.extend(side.to_be_bytes());
            out.extend(2u32.to_be_bytes());
            out
        };
        let check = |bytes: &[u8]| ShotInfo::check(bytes, "image/png");
        let info = check(&png(SHOT_SIDE)).unwrap();
        assert_eq!((info.width, info.height), (SHOT_SIDE, 2));
        assert!(check(&png(SHOT_SIDE + 1)).is_err());
        assert!(check(b"<svg/>").is_err());
        assert_eq!(
            ShotInfo::check(&png(4), "image/webp"),
            Err("图片内容与扩展名不符".to_string())
        );
        let mut big = png(4);
        big.resize(SHOT_BYTES as usize, 0);
        assert!(check(&big).is_ok());
        big.push(0);
        assert_eq!(check(&big), Err("图片超过 2 MB".to_string()));
    }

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
    fn 插件源的名字照地址算_几种写法是一个() {
        for (url, name) in [
            ("https://github.com/acme/kuai-plugins", "acme/kuai-plugins"),
            ("git@github.com:acme/kuai-plugins.git", "acme/kuai-plugins"),
            (
                "https://git.acme.dev:8443/ops/x.git",
                "git.acme.dev:8443/ops/x",
            ),
            // 像 GitHub 的不当 GitHub
            (
                "https://github.com.acme.dev/finmoor/kuai-plugins-official",
                "github.com.acme.dev/finmoor/kuai-plugins-official",
            ),
            ("https://github.com@acme.dev/a/b", "acme.dev/a/b"),
            ("/srv/plugins", "/srv/plugins"),
            ("C:/work/plugins", "C:/work/plugins"),
            ("C:/Users/me/work/plugins", "…/work/plugins"),
        ] {
            assert_eq!(label(url, false), name);
            let spelled = spelled(url);
            assert_eq!(spelled, if name.starts_with('…') { url } else { name });
        }
        for (path, name) in [
            ("/home/me/dotfiles/skills", "dotfiles/skills"),
            ("C:\\work\\kit\\skills\\", "kit/skills"),
            ("C:/skills", "skills"),
            ("/home/me/kit", "kit"),
        ] {
            assert_eq!(folder(path), name);
        }
        assert_eq!(label(OFFICIAL, true), "Kuai 官方");
        assert_ne!(label(OFFICIAL, false), "Kuai 官方");

        let same = |a: &str, b: &str| key(a) == key(b);
        let https = "https://github.com/acme/kuai-plugins";
        for other in [
            "https://github.com/Acme/Kuai-Plugins.git",
            "https://github.com/acme/kuai-plugins/",
            "ssh://git@github.com/acme/kuai-plugins.git",
            "git@github.com:acme/kuai-plugins",
        ] {
            assert!(same(https, other), "{other}");
        }
        assert!(!same(
            https,
            "https://github.com/acme/kuai-plugins-official"
        ));
        assert!(!same(
            "https://git.acme.dev/A/x",
            "https://git.acme.dev/a/x"
        ));
        assert!(same("C:\\work\\plugins\\", "C:/work/plugins"));

        assert_eq!(address(" acme/kuai-plugins "), https);
        for text in [
            https,
            "git@github.com:acme/kuai-plugins",
            "./acme/x",
            "../x",
            "/srv/x",
            "C:/x",
            "a/b/c",
            "acme",
        ] {
            assert_eq!(address(text), text);
        }
    }

    #[test]
    fn 没说哪个源_官方的优先_几个第三方都有的要说清楚() {
        let origin = |url: &str| Origin {
            url: url.to_string(),
            official: url == OFFICIAL,
            ..Origin::default()
        };
        let listed = |name: &str, url: &str| Listed {
            item: Item {
                name: name.to_string(),
                ..Item::default()
            },
            source: url.to_string(),
            ..Listed::default()
        };
        let (one, two) = ("https://github.com/acme/one", "https://git.acme.dev/x/two");
        let listing = Listing {
            sources: [OFFICIAL, one, two].map(origin).to_vec(),
            plugins: vec![
                listed("ntfy", OFFICIAL),
                listed("ntfy", one),
                listed("pods", one),
                listed("pods", two),
                listed("only", two),
            ],
            ..Listing::default()
        };
        let at = |source: &str, name: &str| {
            let found = listing.pick(source, name);
            found.map(|one| one.map(|one| one.source.clone()))
        };
        assert_eq!(at("", "ntfy"), Ok(Some(OFFICIAL.to_string())));
        assert_eq!(at("", "only"), Ok(Some(two.to_string())));
        assert_eq!(at("", "nothing"), Ok(None));
        assert_eq!(
            at("", "pods"),
            Err("多个来源中有「pods」，请指定来源：acme/one、git.acme.dev/x/two".to_string())
        );
        // 源写地址、写显示的名字都行
        for source in [two, "git.acme.dev/x/two", "https://git.acme.dev/x/two.git"] {
            assert_eq!(at(source, "pods"), Ok(Some(two.to_string())));
        }
        assert_eq!(at("acme/one", "ntfy"), Ok(Some(one.to_string())));
        assert_eq!(at("acme/one", "only"), Ok(None));
        assert_eq!(at("acme/none", "ntfy"), Ok(None));
    }
}
