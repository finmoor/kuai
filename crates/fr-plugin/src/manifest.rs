//! 清单文件 `plugin.toml`：能不能用、给谁用都在这里声明，kuaid 不起进程就能比较。
//!
//! 一个功能点由谁做（[`By`]）：插件自己、kuaid 的默认做法、不做。没列的就是不做；列了但版本、系统
//! 不在范围里也是不做。三种情况都不落到默认。

use serde::{Deserialize, Serialize};

use crate::version::{self, Range, Version};

/// 四个组：按组换的单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// 启动、恢复、认会话、读记录、列出对话、能选什么
    Session,
    /// 认画面、发话、打断、回答、运行中换模型和选项
    Screen,
    /// 查额度
    Quota,
    /// 认终端里的路径
    Links,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Session, Group::Screen, Group::Quota, Group::Links];

    pub fn id(self) -> &'static str {
        match self {
            Group::Session => "session",
            Group::Screen => "screen",
            Group::Quota => "quota",
            Group::Links => "links",
        }
    }

    /// 这个组有哪些功能点。写了别的 kuaid 不看。
    pub fn features(self) -> &'static [&'static str] {
        match self {
            Group::Session => &[
                "launch",
                "resume",
                "locate",
                "records",
                "records.image",
                "sessions.list",
                "handoff.path",
                "caps",
            ],
            Group::Screen => &[
                "view",
                "act.send",
                "act.interrupt",
                "act.answer",
                "option:model",
                "option:effort",
                "option:mode",
            ],
            Group::Quota => &["quota"],
            Group::Links => &["links"],
        }
    }
}

/// 一个功能点由谁做。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    /// 插件自己做
    #[default]
    Plugin,
    /// 用 kuaid 的默认做法（只有 [`DEFAULTS`] 里的有）
    Default,
    /// 不做
    None,
}

/// 有默认做法的功能点。
pub const DEFAULTS: [&str; 3] = ["act.send", "act.interrupt", "act.answer"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Windows,
    Linux,
    Macos,
}

impl Os {
    /// 这台主机的系统。
    pub fn here() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Linux
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Macos => "macos",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Manifest {
    pub protocol: u32,
    /// 插件的名字
    pub name: String,
    /// 插件自己的版本
    pub version: String,
    /// 怎么起它，相对清单所在的目录。官方的几家没有（由 kuaid 自己起）
    #[serde(default)]
    pub run: Vec<String>,
    /// 起不来时提示用
    #[serde(default)]
    pub needs: String,
    #[serde(default)]
    pub agent: Option<Agent>,
    /// 程序表里没有的程序，插件另带的定义
    #[serde(default)]
    pub program: Option<ProgramDef>,
    #[serde(default)]
    pub preview: Vec<Preview>,
    /// 插件自己的设置：要人填的几样，握手时带给它
    #[serde(default, rename = "setting")]
    pub settings: Vec<fr_core::form::Field>,
    /// 通知渠道
    #[serde(default)]
    pub notify: Vec<Notify>,
    /// 通知类型：它会报的几类事（`host.notice`），用户按类选要不要
    #[serde(default)]
    pub notice: Vec<NoticeDef>,
    /// 要哪几类发生的事（`events.push`）
    #[serde(default)]
    pub events: Events,
    /// 触发器：叫定时任务运行
    #[serde(default)]
    pub trigger: Vec<Notify>,
    /// 对话能导出成的格式
    #[serde(default)]
    pub export: Vec<Export>,
    /// 菜单里的命令
    #[serde(default)]
    pub command: Vec<CommandDef>,
    /// 能当目录打开的文件（压缩包）
    #[serde(default)]
    pub files: Vec<FilesDef>,
    /// 主机来源：自动列出一批主机
    #[serde(default)]
    pub hosts: Vec<HostsDef>,
    /// 一直跑着：kuaid 起来就起它，没人用也不结束。启用时会告诉用户
    #[serde(default)]
    pub resident: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Agent {
    /// 做哪家程序：程序表里的编号
    #[serde(rename = "for")]
    pub program: String,
    #[serde(default, rename = "group")]
    pub groups: Vec<GroupDef>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GroupDef {
    pub id: Group,
    #[serde(default)]
    pub ranges: Vec<Range>,
    #[serde(default)]
    pub os: Vec<Os>,
    #[serde(default)]
    pub features: Vec<Feature>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Feature {
    pub id: String,
    #[serde(default)]
    pub by: By,
    #[serde(default)]
    pub ranges: Vec<Range>,
    #[serde(default)]
    pub os: Vec<Os>,
    /// 打断用：按哪个键（取第一个；不写是 `esc`）
    #[serde(default)]
    pub keys: Vec<String>,
    /// 发话用：输入框里有没发的字时按这个键清掉，按一次清一行（不写就不清、不发）。清一行要按几个键的
    /// 用空格隔开（`ctrl+u backspace`：清掉这一行、退格接回上一行）
    #[serde(default)]
    pub clear: Option<String>,
    /// 选项用：按这个键换到下一个值，按到状态行上是要的那个为止
    #[serde(default)]
    pub cycle: Option<String>,
    /// 选项用：输入这句、回车打开选项面板，挪到要的那个再按面板写的生效的键
    #[serde(default)]
    pub open: Option<String>,
    /// 选项用：`open` 开出来的先是别的选项的面板（先选模型、再选思考深度）时，这几个面板照指着的那一项
    /// 确认、走过去
    #[serde(default)]
    pub via: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ProgramDef {
    pub id: String,
    pub name: String,
    /// 进程名、命令名
    #[serde(default)]
    pub bins: Vec<String>,
    /// 静默几分钟算待查看
    #[serde(default)]
    pub wait: Option<u32>,
    /// 怎么按会话号继续（休眠后恢复、归档的「继续」）；没写的接不上
    #[serde(default)]
    pub resume: Option<fr_core::program::ResumeDef>,
    /// 怎么安装、更新、登录（「管理此主机 → AI 程序」的按钮）
    #[serde(default)]
    pub setup: Option<fr_core::program::SetupDef>,
    /// 命令参数的写法（开成终端时选模型、定时任务）
    #[serde(default)]
    pub args: Option<fr_core::program::ArgsDef>,
    /// 配置目录（几套配置、几个账号各用各的）：预设里能填，请求的 `ctx.env` 里带着
    #[serde(default)]
    pub config: Option<fr_core::program::ConfigDef>,
}

/// 一个通知渠道（把一件发生的事发到外面），或一种触发器（叫定时任务运行）：编号、名字、要填的几样。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Notify {
    pub id: String,
    /// 给人看的名字；`name_en` 是英文的（没写用 `name`）
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 每个去处（每个任务）要填的：地址、令牌；盯哪个目录
    #[serde(default, rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

/// 一种通知类型：插件自己报的一类事。别处写成 `插件名/编号`。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct NoticeDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 新加的通知渠道默认勾上它：只给要人处理的写
    #[serde(default)]
    pub default: bool,
}

impl NoticeDef {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        let english = fr_core::i18n::lang() == fr_core::i18n::Lang::En;
        match (english, self.name_en.is_empty(), self.name.is_empty()) {
            (true, false, _) => &self.name_en,
            (_, _, false) => &self.name,
            _ => &self.id,
        }
    }
}

/// 菜单里的一条命令（`command.run`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CommandDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 对哪种对象：`session`、`file`、`repo`
    #[serde(default, rename = "where")]
    pub wheres: Vec<String>,
}

impl CommandDef {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        let english = fr_core::i18n::lang() == fr_core::i18n::Lang::En;
        match (english, self.name_en.is_empty(), self.name.is_empty()) {
            (true, false, _) => &self.name_en,
            (_, _, false) => &self.name,
            _ => &self.id,
        }
    }
}

/// 一种导出的格式：把一段对话写成一个文件（`export.render`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Export {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 文件的扩展名（不带点）
    #[serde(default)]
    pub extension: String,
}

impl Export {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        let english = fr_core::i18n::lang() == fr_core::i18n::Lang::En;
        match (english, self.name_en.is_empty(), self.name.is_empty()) {
            (true, false, _) => &self.name_en,
            (_, _, false) => &self.name,
            _ => &self.id,
        }
    }
}

impl Notify {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        let english = fr_core::i18n::lang() == fr_core::i18n::Lang::En;
        match (english, self.name_en.is_empty(), self.name.is_empty()) {
            (true, false, _) => &self.name_en,
            (_, _, false) => &self.name,
            _ => &self.id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Events {
    /// 要哪几类：`ask`、`done`、`task_done`、`task_failed`，或别的插件的 `插件名/编号`
    #[serde(default)]
    pub subscribe: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub name: String,
}

/// 一种能当目录打开的文件（`files.*`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct FilesDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 哪几种系统的主机上有；空的是都有
    #[serde(default)]
    pub os: Vec<Os>,
    /// 后缀，不带点：`zip`、`tar.gz`
    #[serde(default)]
    pub extensions: Vec<String>,
}

impl FilesDef {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        shown(&self.name, &self.name_en, &self.id)
    }

    /// 认哪几种后缀：小写、不带点。
    pub fn suffixes(&self) -> impl Iterator<Item = String> {
        (self.extensions.iter())
            .map(|one| one.trim_start_matches('.').to_lowercase())
            .filter(|one| !one.is_empty())
    }
}

/// 一个主机来源（`hosts.list`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct HostsDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_en: String,
    /// 哪几种系统的主机上有；空的是都有
    #[serde(default)]
    pub os: Vec<Os>,
    /// 几分钟列一次；0 是 10 分钟
    #[serde(default)]
    pub every: u64,
    #[serde(default, rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

impl HostsDef {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        shown(&self.name, &self.name_en, &self.id)
    }
}

/// 照现在的语言写的名字：没写英文的用中文的，都没写用编号。
fn shown<'a>(name: &'a str, name_en: &'a str, id: &'a str) -> &'a str {
    let english = fr_core::i18n::lang() == fr_core::i18n::Lang::En;
    match (english, name_en.is_empty(), name.is_empty()) {
        (true, false, _) => name_en,
        (_, _, false) => name,
        _ => id,
    }
}

/// 这种系统的主机上有没有：没写的都有。
pub fn fits(os: &[Os]) -> bool {
    os.is_empty() || os.contains(&Os::here())
}

/// 名字、编号的写法：小写字母、数字、- 和 _，最多 64 个字。
pub fn valid_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && (text.bytes())
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// 一种里各条的编号：照 [`valid_name`] 写，不重复（别处写成「插件名/编号」）。
fn check_ids<'a>(what: &str, ids: impl Iterator<Item = &'a String>) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for id in ids {
        if !valid_name(id) || seen.contains(&id.as_str()) {
            return Err(format!(
                "{what}的编号只能是小写字母、数字、- 和 _，不能重复：{id}"
            ));
        }
        seen.push(id);
    }
    Ok(())
}

impl Manifest {
    /// 读清单并查一遍：协议对得上、名字像样、区间不重叠不倒着写、组不重复、`default` 只用在有默认
    /// 做法的功能点上。
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let manifest: Manifest = toml::from_str(text).map_err(|err| err.to_string())?;
        if manifest.protocol != crate::PROTOCOL {
            return Err(format!(
                "协议版本对不上：清单是 {}，这里是 {}",
                manifest.protocol,
                crate::PROTOCOL
            ));
        }
        if !valid_name(&manifest.name) {
            return Err("插件的名字只能是小写字母、数字、- 和 _".to_string());
        }
        if let Some(def) = &manifest.program {
            if !valid_name(&def.id) {
                return Err("程序的编号只能是小写字母、数字、- 和 _".to_string());
            }
            def.resume
                .as_ref()
                .map_or(Ok(()), |resume| resume.check())?;
            def.args.as_ref().map_or(Ok(()), |args| args.check())?;
            def.config.as_ref().map_or(Ok(()), |one| one.check())?;
        }
        check_ids("通知渠道", manifest.notify.iter().map(|one| &one.id))?;
        check_ids("通知类型", manifest.notice.iter().map(|one| &one.id))?;
        check_ids("触发器", manifest.trigger.iter().map(|one| &one.id))?;
        check_ids("命令", manifest.command.iter().map(|one| &one.id))?;
        check_ids("导出格式", manifest.export.iter().map(|one| &one.id))?;
        check_ids("文件系统", manifest.files.iter().map(|one| &one.id))?;
        check_ids("主机来源", manifest.hosts.iter().map(|one| &one.id))?;
        for hosts in &manifest.hosts {
            fr_core::form::check_fields(&hosts.fields)?;
        }
        for files in &manifest.files {
            if files.suffixes().next().is_none() {
                return Err(format!("没写认哪几种后缀（extensions）：{}", files.id));
            }
        }
        fr_core::form::check_fields(&manifest.settings)?;
        for channel in &manifest.notify {
            fr_core::form::check_fields(&channel.fields)?;
        }
        for trigger in &manifest.trigger {
            fr_core::form::check_fields(&trigger.fields)?;
            // 每个任务填的随任务发给各端，藏不住
            let secret = |field: &&fr_core::form::Field| field.kind == fr_core::form::Kind::Secret;
            if let Some(field) = trigger.fields.iter().find(secret) {
                return Err(format!(
                    "触发器的字段不能是 secret，请写成插件的设置（[[setting]]）：{}",
                    field.id
                ));
            }
        }
        for command in &manifest.command {
            let known = |one: &String| matches!(one.as_str(), "session" | "file" | "repo");
            if command.wheres.is_empty() || !command.wheres.iter().all(known) {
                return Err(format!(
                    "命令的 where 只能是 session、file、repo，至少写一个：{}",
                    command.id
                ));
            }
        }
        for format in &manifest.export {
            let extension = &format.extension;
            if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(format!(
                    "导出格式的扩展名（extension）只能是字母、数字：{}",
                    format.id
                ));
            }
        }
        for kind in &manifest.events.subscribe {
            let known = match kind.split_once('/') {
                // 自己报的不能自己订：会来回叫
                Some((plugin, id)) => {
                    valid_name(plugin) && valid_name(id) && plugin != manifest.name
                }
                None => fr_core::notice::Kind::by_id(kind).is_some(),
            };
            if !known {
                return Err(format!("没有这一类事，或是它自己报的：{kind}"));
            }
        }
        if let Some(agent) = &manifest.agent {
            if agent.program.is_empty() {
                return Err("没写做哪家程序（for）".to_string());
            }
            let mut seen = Vec::new();
            for group in &agent.groups {
                if seen.contains(&group.id) {
                    return Err(format!("组 {} 写了两次", group.id.id()));
                }
                seen.push(group.id);
                version::check(&group.ranges)?;
                let mut ids: Vec<&str> = Vec::new();
                for feature in &group.features {
                    if ids.contains(&feature.id.as_str()) {
                        return Err(format!("功能点 {} 写了两次", feature.id));
                    }
                    ids.push(&feature.id);
                    version::check(&feature.ranges)?;
                    // 选项写了轮换的键就有默认做法：按到状态行上是要的那个值为止
                    // 写了怎么打开面板的也有：挪到要的那个值再按生效的键
                    let cycled = feature.id.starts_with("option:")
                        && (feature.cycle.is_some() || feature.open.is_some());
                    if feature.by == By::Default
                        && !cycled
                        && !DEFAULTS.contains(&feature.id.as_str())
                    {
                        return Err(format!("功能点 {} 没有默认做法", feature.id));
                    }
                }
            }
        }
        Ok(manifest)
    }

    /// 清单里写了而没人看的：键（[`crate::unread`]）、没有的功能点。多半是写错了名字。读清单时不因为它们报错
    /// （给新版写的清单在旧版上还能用），`kuai plugin check` 提出来。
    pub fn unread(text: &str) -> Vec<String> {
        let mut found = (toml::from_str::<serde_json::Value>(text).ok())
            .and_then(|value| crate::unread::unread::<Manifest>(&value).ok())
            .unwrap_or_default();
        let manifest: Option<Manifest> = toml::from_str(text).ok();
        let groups = (manifest.and_then(|manifest| manifest.agent)).map(|agent| agent.groups);
        for (at, group) in groups.iter().flatten().enumerate() {
            for (index, feature) in group.features.iter().enumerate() {
                if !group.id.features().contains(&feature.id.as_str()) {
                    let id = &feature.id;
                    found.push(format!("agent.group[{at}].features[{index}].id = {id}"));
                }
            }
        }
        found
    }

    /// 插件的身份里给人看的那一半：`名字@版本`。
    pub fn label(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    /// 这个组在这个版本、这种系统上做不做。
    pub fn group(&self, group: Group, version: Option<&Version>, os: Os) -> Option<&GroupDef> {
        let found = (self.agent.as_ref()?.groups.iter()).find(|def| def.id == group)?;
        (version::covers(&found.ranges, version) && (found.os.is_empty() || found.os.contains(&os)))
            .then_some(found)
    }

    /// 一个功能点由谁做。没列的、不在范围里的都是 [`By::None`]。
    pub fn does(&self, group: Group, feature: &str, version: Option<&Version>, os: Os) -> By {
        (self.feature(group, feature, version, os)).map_or(By::None, |one| one.by)
    }

    /// 一个功能点的声明。没列的、不在范围里的是 `None`。
    pub fn feature(
        &self,
        group: Group,
        feature: &str,
        version: Option<&Version>,
        os: Os,
    ) -> Option<&Feature> {
        let def = self.group(group, version, os)?;
        (def.features.iter())
            .find(|one| one.id == feature)
            .filter(|one| {
                version::covers(&one.ranges, version) && (one.os.is_empty() || one.os.contains(&os))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"
protocol = 4
name = "pi-screen-fix"
version = "0.2.0"
run = ["node", "main.js"]
needs = "Node.js 20 以上"

[agent]
for = "pi"

[[agent.group]]
id = "screen"
ranges = [{ since = "1.2.0" }]
os = ["linux", "macos"]
features = [
  { id = "view" },
  { id = "act.send", by = "default" },
  { id = "act.answer", ranges = [{ since = "1.3.0" }] },
  { id = "option:model" },
]
"#;

    #[test]
    fn 读清单_功能点由谁做() {
        let manifest = Manifest::parse(TEXT).unwrap();
        assert_eq!(manifest.label(), "pi-screen-fix@0.2.0");
        let v = |text: &str| Version::parse(text);
        let does = |feature: &str, version: &str, os: Os| {
            manifest.does(Group::Screen, feature, v(version).as_ref(), os)
        };
        assert_eq!(does("view", "1.2.0", Os::Linux), By::Plugin);
        assert_eq!(does("act.send", "1.2.0", Os::Linux), By::Default);
        // 没列的、版本不够的、系统不对的都是不做，不落到默认
        assert_eq!(does("act.interrupt", "1.2.0", Os::Linux), By::None);
        assert_eq!(does("act.answer", "1.2.5", Os::Linux), By::None);
        assert_eq!(does("act.answer", "1.3.0", Os::Linux), By::Plugin);
        assert_eq!(does("view", "1.1.9", Os::Linux), By::None);
        assert_eq!(does("view", "1.2.0", Os::Windows), By::None);
        // 认不出版本当最新
        assert_eq!(
            manifest.does(Group::Screen, "act.answer", None, Os::Linux),
            By::Plugin
        );
        assert_eq!(
            manifest.does(Group::Session, "locate", None, Os::Linux),
            By::None
        );
    }

    #[test]
    fn 写错的清单装不进来() {
        let bad = |from: &str, to: &str| Manifest::parse(&TEXT.replace(from, to)).is_err();
        assert!(bad("protocol = 4", "protocol = 1"));
        assert!(bad("pi-screen-fix", "Pi Fix"));
        assert!(bad(
            "{ id = \"view\" }",
            "{ id = \"view\", by = \"default\" }"
        ));
        assert!(bad(
            "ranges = [{ since = \"1.2.0\" }]",
            "ranges = [{ since = \"2.0\", until = \"1.0\" }]"
        ));
        assert!(bad("{ id = \"option:model\" }", "{ id = \"view\" }"));
        // 自带的程序：几张小表各自查
        let program = |more: &str| {
            let text = format!("{TEXT}\n[program]\nid = \"pi\"\nname = \"pi\"\n{more}");
            Manifest::parse(&text)
        };
        let good = program(r#"config = { env = "PI_DIR", dir = ".pi/agent" }"#).unwrap();
        let config = good.program.unwrap().config.unwrap();
        assert_eq!((&*config.env, &*config.dir), ("PI_DIR", ".pi/agent"));
        for more in [
            r#"config = { env = "PI DIR", dir = ".pi/agent" }"#,
            r#"config = { env = "PI_DIR", dir = "~/.pi" }"#,
            r#"config = { env = "PI_DIR" }"#,
            r#"resume = { last = "-c" }"#,
            r#"args = { model = "" }"#,
        ] {
            assert!(program(more).is_err(), "{more}");
        }
    }

    #[test]
    fn 写错名字的不挡着装_找得出来() {
        let text = (TEXT.replace("needs = ", "need = ").replace("since", "from"))
            .replace("option:model", "options:model")
            + "\n[[notice]]\nid = \"low\"\ndefualt = true\n";
        assert!(Manifest::parse(&text).is_ok());
        assert_eq!(
            Manifest::unread(&text),
            [
                "agent.group[0].features[2].ranges[0].from",
                "agent.group[0].ranges[0].from",
                "need",
                "notice[0].defualt",
                "agent.group[0].features[3].id = options:model",
            ]
        );
        assert!(Manifest::unread(TEXT).is_empty());
    }

    #[test]
    fn 各种编号照一个规矩查_触发器的字段不许是密码类() {
        let with = |more: &str| Manifest::parse(&format!("{TEXT}\n{more}"));
        for (kind, more) in [
            ("notify", ""),
            ("notice", ""),
            ("trigger", ""),
            ("command", "where = [\"repo\"]"),
            ("export", "extension = \"html\""),
            ("files", "extensions = [\"zip\"]"),
            ("hosts", ""),
        ] {
            let one = |id: &str| format!("[[{kind}]]\nid = \"{id}\"\n{more}\n");
            assert!(with(&one("a")).is_ok(), "{kind}");
            assert!(with(&one("")).is_err(), "{kind}");
            assert!(with(&one("a/b")).is_err(), "{kind}");
            assert!(with(&(one("a") + &one("a"))).is_err(), "{kind}");
        }
        assert!(with("[[command]]\nid = \"a\"\nwhere = []").is_err());
        assert!(with("[[command]]\nid = \"a\"\nwhere = [\"page\"]").is_err());
        assert!(with("[[export]]\nid = \"a\"\nextension = \".html\"").is_err());
        assert!(with("[[files]]\nid = \"a\"\nextensions = [\".\"]").is_err());
        let field = |kind: &str| {
            with(&format!(
                "[[trigger]]\nid = \"a\"\n[[trigger.field]]\nid = \"b\"\nkind = \"{kind}\""
            ))
        };
        assert!(field("text").is_ok() && field("secret").is_err());
    }

    #[test]
    fn 通知类型_默认勾不勾_订别家的可以订自己的不行() {
        let with = |more: &str| Manifest::parse(&format!("{TEXT}\n{more}"));
        let good = with("[[notice]]\nid = \"low\"\nname = \"磁盘将满\"\ndefault = true");
        assert!(good.unwrap().notice[0].default);
        assert!(with("[events]\nsubscribe = [\"ask\", \"disk-watch/low\"]").is_ok());
        assert!(with("[events]\nsubscribe = [\"pi-screen-fix/low\"]").is_err());
        assert!(with("[events]\nsubscribe = [\"plugin\"]").is_err());
    }
}
