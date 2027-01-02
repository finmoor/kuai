//! 清单文件 `plugin.toml`：能不能用、给谁用都在这里声明，kuaid 不起进程就能比较。
//!
//! 一个功能点由谁做（[`By`]）：插件自己、kuaid 的默认做法、不做。没列的就是不做；列了但版本、系统
//! 不在范围里也是不做。三种情况都不落到默认。

use std::collections::BTreeMap;

use fr_core::connect::{View, Way};
use fr_core::i18n::{either, tr};
use fr_core::library::{Given, Item};
use fr_core::link_rule::opens;
use fr_core::offers::{Client, Offer, What};
use fr_core::tf;
use fr_core::uses::{Access, Grant, Uses};
use serde::{Deserialize, Serialize};

use crate::cells;
use crate::version::{self, Range, Version};

/// 三个组：按组换的单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// 启动、恢复、认会话、读记录、列出对话、能选什么
    Session,
    /// 认画面、发话、打断、回答、运行中换模型和选项
    Screen,
    /// 查额度
    Quota,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Session, Group::Screen, Group::Quota];

    pub fn id(self) -> &'static str {
        match self {
            Group::Session => "session",
            Group::Screen => "screen",
            Group::Quota => "quota",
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
                "sessions.search",
                "handoff.path",
                "carry",
                "carry.sync",
                "carry.own",
                "service.sync",
                "caps",
                "oneshot",
            ],
            Group::Screen => &[
                "view",
                "act.send",
                "act.interrupt",
                "act.push",
                "act.answer",
                "act.aside",
                "option:model",
                "option:effort",
                "option:mode",
                "option:tier",
            ],
            Group::Quota => &["quota", "quota.reset"],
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
pub const DEFAULTS: [&str; 5] = [
    "act.send",
    "act.interrupt",
    "act.push",
    "act.answer",
    "act.aside",
];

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
    /// 一句话说它做什么；`about_en` 是英文的
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub about_en: String,
    /// 怎么起它，相对清单所在的目录。官方的几家没有（由 kuaid 自己起）
    #[serde(default)]
    pub run: Vec<String>,
    /// 要先装什么：起不来时提示用；`needs_en` 是英文的
    #[serde(default)]
    pub needs: String,
    #[serde(default)]
    pub needs_en: String,
    /// 会用到什么，启用前给人看；没写是「作者未声明」
    #[serde(default)]
    pub uses: Option<Uses>,
    /// 要用户给的权限：没写的用不了
    #[serde(default)]
    pub grant: Grant,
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
    /// 定时任务运行什么（`[[job]]`，`job.plan`）
    #[serde(default)]
    pub job: Vec<Notify>,
    /// 定时任务运行前后的步骤（`[[step]]`，`step.run`）
    #[serde(default)]
    pub step: Vec<StepDef>,
    /// 运行环境：程序放在里面运行（`[[runner]]`，`runner.wrap`）
    #[serde(default)]
    pub runner: Vec<Notify>,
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
    /// 接入方式：不经 ssh 怎么进到一台主机里
    #[serde(default)]
    pub reach: Vec<ReachDef>,
    /// 连接方式：远程页里不用 SSH 的主机
    #[serde(default)]
    pub connect: Vec<ConnectDef>,
    /// 终端、对话、提交说明里认的链接（`[[link]]`）
    #[serde(default)]
    pub link: Vec<LinkDef>,
    /// 输入框里打 `@` 时的候选（`[[mention]]`）
    #[serde(default)]
    pub mention: Vec<MentionDef>,
    /// 密钥来源：密码存成引用，要用时向它取（`[[secret]]`）
    #[serde(default)]
    pub secret: Vec<SecretDef>,
    /// 自带的技能（`[[skill]]`）
    #[serde(default)]
    pub skill: Vec<SkillDef>,
    /// 自带的 MCP 服务（`[[mcp]]`）
    #[serde(default)]
    pub mcp: Vec<McpDef>,
    /// 技能、MCP 服务的目录，列在添加页里（`[[catalog]]`）
    #[serde(default)]
    pub catalog: Vec<CatalogDef>,
    /// AI 会话开头多带的一段（`[[context]]`）
    #[serde(default)]
    pub context: Vec<ContextDef>,
    /// 终端里开的 shell 怎么写（`[[shell]]`）
    #[serde(default)]
    pub shell: Vec<ShellDef>,
    /// 标题栏上的页面（`[[page]]`）
    #[serde(default)]
    pub page: Vec<PageDef>,
    /// 别处的一块（`[[panel]]`）
    #[serde(default)]
    pub panel: Vec<PanelDef>,
    /// 托管平台（`[[forge]]`）
    #[serde(default)]
    pub forge: Vec<ForgeDef>,
    /// 一直跑着：kuaid 起来就起它，没人用也不结束。启用时会告诉用户
    #[serde(default)]
    pub resident: bool,
    /// 写了、这一版不认得的种类（最上面的 `[[…]]`，见 [`KINDS`]）
    #[serde(skip)]
    pub unknown: Vec<String>,
}

/// 清单的头几样：别的版本的协议写的也读得出来。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Shelved {
    protocol: u32,
    name: String,
    version: String,
    about: String,
    about_en: String,
}

/// 清单最上面认得的 `[[…]]`。
const KINDS: [&str; 25] = [
    "setting", "notify", "notice", "trigger", "job", "step", "runner", "export", "command",
    "preview", "files", "hosts", "reach", "connect", "link", "mention", "secret", "shell", "page",
    "panel", "forge", "mcp", "skill", "catalog", "context",
];

/// 插件库的目录里的一种，这一版认不认得。
pub fn knows_kind(kind: &str) -> bool {
    kind == "agent" || (kind != "setting" && KINDS.contains(&kind))
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Agent {
    /// 做哪家程序：程序表里的编号
    #[serde(rename = "for")]
    pub program: String,
    #[serde(default, rename = "group")]
    pub groups: Vec<GroupDef>,
    /// 起它时怎么带上 Kuai 的 MCP 服务
    #[serde(default)]
    pub carry: Option<CarryDef>,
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
    /// 旁问用：用户以这几个词开头的话是旁问（`/btw`）。默认做法用头一个，后面接上问的话敲进去
    #[serde(default)]
    pub words: Vec<String>,
    /// 旁问用：再问一句时，程序看得到前几条
    #[serde(default)]
    pub again: bool,
    /// 旁问用，默认做法：只敲 `words` 的头一个、回车重新打开答案，再按这个键把它交给子任务
    #[serde(default)]
    pub fork: Option<String>,
    /// 打断用：依次按哪几个键（不写是一个 `esc`）。按到程序停下为止
    #[serde(default)]
    pub keys: Vec<String>,
    /// 发话用：输入框里有没发的字时按这个键清掉，按一次清一行（不写就不清、不发）。清一行要按几个键的
    /// 用空格隔开（`ctrl+u backspace`：清掉这一行、退格接回上一行）
    #[serde(default)]
    pub clear: Option<String>,
    /// 发话、打断用：对派出去的子任务也能做（`act.*` 的 `sub`；默认做法照 [`crate::proto::View::mates`] 挪过去再做）
    #[serde(default)]
    pub subs: bool,
    /// 选项用：按这个键换到下一个值，按到状态行上是要的那个为止
    #[serde(default)]
    pub cycle: Option<String>,
    /// 选项用：`cycle` 照什么先后轮（`caps` 里的编号），不是每个会话都有的也写上。换权限模式时靠它看途中经不经过
    /// 「完全访问」
    #[serde(default)]
    pub order: Vec<String>,
    /// 选项用：输入这句、回车打开选项面板，挪到要的那个再按面板写的生效的键
    #[serde(default)]
    pub open: Option<String>,
    /// 选项用：`open` 开出来的先是别的选项的面板（先选模型、再选思考深度）时，这几个面板照指着的那一项
    /// 确认、走过去
    #[serde(default)]
    pub via: Vec<String>,
    /// 速度档用：输入这句、回车开关一档，`{name}` 是那一档名字的小写（`/{name}`：`/fast`）。开着的再输一次是
    /// 关掉，换没换成看状态行（[`crate::proto::Status::tier`]）
    #[serde(default)]
    pub toggle: Option<String>,
    /// 认画面用：每行带上头一个字的样子（[`crate::proto::Line::style`]），颜色变了也再问。指着哪一项只靠颜色分的程序用
    #[serde(default)]
    pub colors: bool,
}

impl Feature {
    /// 换选项有默认做法：写了轮换的键（按到状态行上是要的那个值为止）、怎么打开面板（挪到要的那个值再按生效的键），
    /// 速度档写了开关的命令。
    pub fn turns(&self) -> bool {
        match self.id.as_str() {
            "option:tier" => self.toggle.is_some(),
            id => id.starts_with("option:") && (self.cycle.is_some() || self.open.is_some()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ProgramDef {
    pub id: String,
    pub name: String,
    /// 进程名、命令名
    #[serde(default)]
    pub bins: Vec<String>,
    /// 标志：插件目录里的一个 SVG 文件，单色
    #[serde(default)]
    pub icon: String,
    /// 标志的颜色，如 `#6950ef`
    #[serde(default)]
    pub color: String,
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
    /// 干活时屏幕底部的字，没有插件认画面时照它认在不在干活
    #[serde(default)]
    pub busy: Vec<String>,
    /// 回答那一段开头的符号，一个字
    #[serde(default)]
    pub reply: String,
    /// Windows 上收不到粘贴标记、照按键来得快不快认粘贴的程序：几行的话，行与行之间按哪个键（只换行、不发送
    /// 的，如 `alt+enter`）。见 [`fr_core::program::Term::newline`]
    #[serde(default)]
    pub newline: String,
    /// 单独贴进去的一个图片路径，它换成附件（框里不再是那行路径）。见 [`fr_core::program::Term::attach`]
    #[serde(default)]
    pub attach: bool,
    /// 起它时怎么带上 Kuai 的 MCP 服务：没有代码的程序照它写
    #[serde(default)]
    pub carry: Option<CarryDef>,
}

/// 起一家程序时怎么带上 Kuai 替会话准备的（`[program.carry]`；有 agent 实现的写 `[agent.carry]`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CarryDef {
    /// MCP 服务怎么给它；不写是由 `carry.apply` 说，也没有的就不带
    pub mcp: Option<CarryMcp>,
    /// 认旧的 SSE 传输
    pub sse: bool,
    /// 从哪一版起认技能目录里的链接（Windows 上是目录联接）；不写是都认。更早的放副本
    pub skill_links: String,
    /// 哪个参数让它能读写会话目录以外的一个目录（`--add-dir`），几个目录写几次；不写是不用说
    pub dirs: String,
    /// 项目的说明怎么给它；不写的，带得上 MCP 服务的给一个工具去读
    pub note: Option<CarryNote>,
}

/// 写一个。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CarryNote {
    /// 把一个文件里的话加进系统提示词的参数（`--append-system-prompt`）
    pub flag: String,
    /// `dirs` 带上的目录里，它会读叫这个名字的规则文件（`AGENTS.md`）
    pub rules: String,
    /// 由 `carry.apply` 带上
    pub apply: bool,
}

/// `flag`、`file` 写一个。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CarryMcp {
    /// 写成一个文件，路径传给这个参数（`--mcp-config`）
    pub flag: String,
    /// 只认自己的配置文件的：是哪个（`~/…`）。写进去以前问用户，只动 Kuai 加的条目
    pub file: String,
    /// 服务放在文件里的哪一项
    pub at: String,
    pub format: McpFormat,
}

/// 一个服务在 JSON 里怎么写。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum McpFormat {
    /// `command`、`args`、`env`；网址型 `type`、`url`、`headers`
    #[default]
    #[serde(rename = "mcpServers")]
    Servers,
    /// 网址写成 `httpUrl`（Gemini CLI 一系）
    #[serde(rename = "httpUrl")]
    HttpUrl,
    /// 网址写成 `serverUrl`（Antigravity）
    #[serde(rename = "serverUrl")]
    ServerUrl,
}

// ---------- 各种功能点 ----------
//
// 每种都有的几样：`id`（别处写成 `插件名/编号`）、`name`、`name_en`（没写用 `name`）、`os`（哪几种系统的
// 主机上有，空的是都有）、`clients`（哪几端上有，空的是都有）、`icon`（插件目录里的一个 SVG 文件，单色）。

/// 一个通知渠道（把一件发生的事发到外面）、一种触发器（叫定时任务运行），或一种任务（定时任务运行什么）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Notify {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 每个去处（每个任务）要填的：地址、令牌；盯哪个目录
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

/// 定时任务运行前后的一步。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StepDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 能放在哪：运行前 `before`，运行后 `after`
    #[serde(default = "both")]
    pub when: Vec<fr_core::steps::When>,
    /// 每个任务里要填的
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

fn both() -> Vec<fr_core::steps::When> {
    use fr_core::steps::When;
    vec![When::Before, When::After]
}

/// 一种通知类型：插件自己报的一类事。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NoticeDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 新加的通知渠道默认勾上它：只给要人处理的写
    pub default: bool,
}

/// 一条命令（`command.run`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CommandDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 放在哪几处（[`fr_core::offers::WHERES`]）
    #[serde(rename = "where")]
    pub wheres: Vec<String>,
    /// 放在输入框里的（`input`）打什么运行它，不带 `/`；不写用 `id`
    pub slash: String,
}

impl CommandDef {
    /// 这一版认得的几处。
    pub fn known(&self) -> Vec<String> {
        let known = |one: &&String| fr_core::offers::WHERES.contains(&one.as_str());
        self.wheres.iter().filter(known).cloned().collect()
    }

    /// 放在输入框里的打什么；不放在那里的是空的。
    pub fn typed(&self) -> String {
        match (self.wheres.iter().any(|one| one == "input"), &*self.slash) {
            (false, _) => String::new(),
            (true, "") => self.id.clone(),
            (true, slash) => slash.to_string(),
        }
    }
}

/// 一种导出的格式：把一段对话写成一个文件（`export.render`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Export {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 文件的扩展名（不带点）
    pub extension: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Events {
    /// 要哪几类：`ask`、`done`、`task_done`、`task_failed`，或别的插件的 `插件名/编号`
    #[serde(default)]
    pub subscribe: Vec<String>,
}

/// 一种能预览的文件（`preview.open`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Preview {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 扩展名，不带点：`docx`
    pub extensions: Vec<String>,
    /// 能当文字打开的（`.ipynb`）也先给预览看；不写的先给原文，能切换
    pub first: bool,
}

/// 一种能当目录打开的文件（`files.*`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FilesDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 后缀，不带点：`zip`、`tar.gz`
    pub extensions: Vec<String>,
}

/// 一个主机来源（`hosts.list`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HostsDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 几分钟列一次；0 是 10 分钟
    pub every: u64,
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

/// 一种接入方式（`reach.command`）：不经 ssh 怎么进到一台主机。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReachDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 每台主机要填的
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

/// 一种连接方式（`connect.open`）：远程页里不用 SSH 的主机。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ConnectDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 能怎么看：`terminal`
    pub views: Vec<View>,
    /// 视图写在切换上的名字，默认「终端」「文件」「网页」
    pub names: BTreeMap<View, String>,
    pub names_en: BTreeMap<View, String>,
    /// 列表、顶栏上写的地址：`{host}:{port}`。不写的把填了的连着写
    pub address: String,
    /// 能经跳板机连：主机、端口是哪两个字段
    pub tunnel: Vec<String>,
    /// 每台主机要填的
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

impl ConnectDef {
    fn way(&self) -> Way {
        Way {
            views: self.views.clone(),
            names: self.names.clone(),
            names_en: self.names_en.clone(),
            address: self.address.clone(),
            tunnel: self.tunnel.clone(),
        }
    }
}

/// 一种链接（[`fr_core::link_rule`]）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LinkDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 正则（regex-lite 的写法）
    pub pattern: String,
    /// 点了打开的网址：`{0}` 整段、`{1}` 第几个括号、`{设置的编号}`、`{web}` 仓库的网页；不写的交给插件
    /// （`link.open`）
    pub url: String,
    /// 只在这几家程序的终端、对话里认；不写是哪都认
    pub programs: Vec<String>,
}

impl LinkDef {
    /// 正则编译得过，网址是网页、花括号里的都换得了。
    fn check(&self, settings: &[fr_core::form::Field]) -> Result<(), String> {
        let id = &self.id;
        let pattern = fr_core::link_rule::compile(&self.pattern)
            .map_err(|err| tf!("链接 {id} 的正则（pattern）无效：{err}", id, err = err))?;
        for hole in fr_core::link_rule::holes(&self.url) {
            let known = match hole.parse::<usize>() {
                Ok(at) => at < pattern.captures_len(),
                // 随清单发给各端，藏不住
                Err(_) => {
                    let setting = settings.iter().find(|field| field.id == hole);
                    hole == "web"
                        || setting.is_some_and(|one| one.kind != fr_core::form::Kind::Secret)
                }
            };
            if !known {
                return Err(tf!(
                    "链接 {id} 的 url 中有无法识别的 {hole}：可用 {0}、{1} 等捕获组、{web}、设置的编号（密码除外）",
                    id,
                    hole = format!("{{{hole}}}")
                ));
            }
        }
        // 开头换得了的（`{base}/browse`）到换好了再看
        match self.url.is_empty() || self.url.starts_with('{') || opens(&self.url) {
            true => Ok(()),
            false => Err(tf!("链接 {id} 的 url 只能是 http、https 网址", id)),
        }
    }
}

/// 一种 `@` 候选（`mention.list`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MentionDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
}

/// 插件自带的 MCP 服务（`[[mcp]]`）：进 Kuai 的清单，用户按程序、按项目开关。`run`、`url` 写一个。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct McpDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 在插件目录里运行的命令
    pub run: Vec<String>,
    pub url: String,
    /// 环境变量（`run`）、请求头（`url`）。`{setting:名字}` 换成插件设置里填的
    pub env: BTreeMap<String, String>,
}

/// 插件自带的技能（`[[skill]]`）：放进各家 AI 程序的技能目录，用户按程序开关。只声明，不问插件。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SkillDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 技能在插件目录里的哪个目录（里面有 `SKILL.md`）
    pub dir: String,
}

/// 一个目录（`catalog.search`）：公司内部的技能、MCP 服务，搜的时候才问。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CatalogDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 里面有什么：`skill`、`mcp`
    pub kinds: Vec<fr_core::source::What>,
}

/// AI 会话开头多带的一段（`context.open`）：团队规范、别的系统里查来的。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ContextDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
}

/// 一个密钥来源（`secret.list`、`secret.get`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SecretDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
}

/// 一种 shell（[`fr_core::shell`]）。只声明，不问插件。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ShellDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    #[serde(flatten)]
    pub rule: fr_core::shell::Def,
}

/// 标题栏上的一个页面（`view.open`）。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct PageDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 名字让用户定：插件的哪个设置（`[[setting]]`）；没填时用 `name`
    pub name_from: String,
    /// 放在标题栏上；不放的从快速打开、插件自己的命令打开
    pub bar: bool,
}

impl Default for PageDef {
    fn default() -> PageDef {
        PageDef {
            id: String::new(),
            name: String::new(),
            name_en: String::new(),
            os: Vec::new(),
            clients: Vec::new(),
            icon: String::new(),
            name_from: String::new(),
            bar: true,
        }
    }
}

impl PageDef {
    fn check(&self, settings: &[fr_core::form::Field]) -> Result<(), String> {
        let known = |field: &fr_core::form::Field| {
            field.id == self.name_from && field.kind == fr_core::form::Kind::Text
        };
        match self.name_from.is_empty() || settings.iter().any(known) {
            true => Ok(()),
            false => Err(tf!(
                "页面 {id} 的 name_from 应为 text 设置（[[setting]]）的编号：{name}",
                id = self.id,
                name = self.name_from
            )),
        }
    }
}

/// 别处的一块（`view.open`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PanelDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    /// 在哪：`session`，会话详情里的一节
    #[serde(rename = "where")]
    pub place: String,
}

/// 一种托管平台（[`fr_core::hosting`]）。写了 `features` 的由插件读、由插件做（`forge.*`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ForgeDef {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub os: Vec<Os>,
    pub clients: Vec<Client>,
    pub icon: String,
    #[serde(flatten)]
    pub rule: fr_core::hosting::Def,
    /// 每个主机名要填的：令牌、接口的地址
    #[serde(rename = "field")]
    pub fields: Vec<fr_core::form::Field>,
}

/// 每种都有的几样。
pub struct Head<'a> {
    /// 哪一种（[`KINDS`]）；[`Manifest::heads`] 填
    pub kind: &'static str,
    pub id: &'a String,
    pub name: &'a str,
    pub name_en: &'a str,
    pub os: &'a [Os],
    pub clients: &'a [Client],
    /// 图标：插件目录里的文件；没有是空的
    pub icon: &'a str,
}

macro_rules! headed {
    ($($kind:ident)*) => {$(
        impl $kind {
            /// 照现在的语言写的名字。
            pub fn shown(&self) -> &str {
                fr_core::i18n::either(&self.name, &self.name_en, &self.id)
            }

            fn head(&self) -> Head<'_> {
                Head {
                    kind: "",
                    id: &self.id,
                    name: &self.name,
                    name_en: &self.name_en,
                    os: &self.os,
                    clients: &self.clients,
                    icon: &self.icon,
                }
            }
        }
    )*};
}

headed!(
    Notify NoticeDef CommandDef Export Preview FilesDef HostsDef ReachDef ConnectDef LinkDef MentionDef
    SecretDef ShellDef PageDef PanelDef ForgeDef StepDef McpDef SkillDef CatalogDef ContextDef
);

/// 后缀的写法归一：小写、不带点，去掉空的。
fn suffixes(list: &[String]) -> Vec<String> {
    (list.iter())
        .map(|one| one.trim_start_matches('.').to_lowercase())
        .filter(|one| !one.is_empty())
        .collect()
}

/// 这种系统的主机上有没有：没写的都有。
pub fn fits(os: &[Os]) -> bool {
    os.is_empty() || os.contains(&Os::here())
}

/// 两条各限了几样（不写是都行），有没有都在的时候。
fn overlap<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.is_empty() || b.is_empty() || a.iter().any(|one| b.contains(one))
}

/// 名字、编号的写法：小写字母、数字、- 和 _，最多 64 个字。
pub fn valid_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && (text.bytes())
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// `value`（清单里的 `at`）里头一处会改屏幕的字（[`fr_core::printable::is_bad`]）在哪一项。
fn unprintable(at: &str, value: &toml::Value) -> Option<String> {
    let under = |key: &str| match at {
        "" => key.to_string(),
        at => format!("{at}.{key}"),
    };
    match value {
        toml::Value::String(text) => text
            .contains(fr_core::printable::is_bad)
            .then(|| at.to_string()),
        toml::Value::Array(all) => all.iter().find_map(|one| unprintable(at, one)),
        toml::Value::Table(all) => (all.iter())
            .find_map(|(key, one)| unprintable(&under(&fr_core::printable::line(key)), one)),
        _ => None,
    }
}

/// 一种里各条的编号照 [`valid_name`] 写，不重复；图标是插件目录里的一个 SVG 文件。
fn check_heads(heads: &[Head]) -> Result<(), String> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for Head { kind, id, icon, .. } in heads {
        if !valid_name(id) || seen.contains(&(kind, id.as_str())) {
            return Err(tf!(
                "[[{kind}]] 的编号只能包含小写字母、数字、-、_，且不能重复：{id}",
                kind,
                id
            ));
        }
        check_icon(&format!("[[{kind}]]"), icon)?;
        seen.push((kind, id));
    }
    Ok(())
}

/// 写的是插件目录里头的一处。空的一段：写成了完整的路径，或者 `\\服务器\共享` 这样的。
fn inside(path: &str) -> bool {
    (path.split(['/', '\\'])).all(|part| !["", ".."].contains(&part) && !part.contains(':'))
}

/// 图标是插件目录里的一个 SVG 文件；没写的不算错。
fn check_icon(at: &str, icon: &str) -> Result<(), String> {
    if !icon.is_empty() && !(icon.ends_with(".svg") && inside(icon)) {
        return Err(tf!(
            "{at} 的图标（icon）只能是插件目录中的 .svg 文件：{icon}",
            at,
            icon
        ));
    }
    Ok(())
}

/// 一种的各条，写上是哪一种。
fn each<'a, T>(
    kind: &'static str,
    list: &'a [T],
    head: fn(&'a T) -> Head<'a>,
) -> impl Iterator<Item = Head<'a>> {
    (list.iter()).map(move |one| Head { kind, ..head(one) })
}

impl Manifest {
    /// 起它那家程序时怎么带上 Kuai 的 MCP 服务。
    pub fn carry(&self) -> Option<&CarryDef> {
        let agent = self.agent.as_ref().and_then(|agent| agent.carry.as_ref());
        agent.or_else(|| self.program.as_ref()?.carry.as_ref())
    }

    /// 要先装什么，照现在的语言。
    pub fn needs(&self) -> &str {
        either(&self.needs, &self.needs_en, "")
    }

    /// 带来的各样，照种类排。
    pub fn heads(&self) -> Vec<Head<'_>> {
        each("notify", &self.notify, Notify::head)
            .chain(each("notice", &self.notice, NoticeDef::head))
            .chain(each("trigger", &self.trigger, Notify::head))
            .chain(each("job", &self.job, Notify::head))
            .chain(each("step", &self.step, StepDef::head))
            .chain(each("runner", &self.runner, Notify::head))
            .chain(each("command", &self.command, CommandDef::head))
            .chain(each("export", &self.export, Export::head))
            .chain(each("preview", &self.preview, Preview::head))
            .chain(each("files", &self.files, FilesDef::head))
            .chain(each("hosts", &self.hosts, HostsDef::head))
            .chain(each("reach", &self.reach, ReachDef::head))
            .chain(each("connect", &self.connect, ConnectDef::head))
            .chain(each("link", &self.link, LinkDef::head))
            .chain(each("mention", &self.mention, MentionDef::head))
            .chain(each("secret", &self.secret, SecretDef::head))
            .chain(each("shell", &self.shell, ShellDef::head))
            .chain(each("page", &self.page, PageDef::head))
            .chain(each("panel", &self.panel, PanelDef::head))
            .chain(each("forge", &self.forge, ForgeDef::head))
            .chain(each("mcp", &self.mcp, McpDef::head))
            .chain(each("skill", &self.skill, SkillDef::head))
            .chain(each("catalog", &self.catalog, CatalogDef::head))
            .chain(each("context", &self.context, ContextDef::head))
            .collect()
    }

    /// 读清单并查一遍：协议对得上、名字像样、区间不重叠不倒着写、组不重复、`default` 只用在有默认
    /// 做法的功能点上。
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut manifest: Manifest = cells::from_toml(text)?;
        // 启用前在终端里给人看的几行，不许它改掉
        let all = text.parse::<toml::Table>().unwrap_or_default();
        if let Some(at) = unprintable("", &toml::Value::Table(all)) {
            return Err(tf!("{at} 中有控制字符", at));
        }
        if manifest.protocol != crate::PROTOCOL {
            return Err(tf!(
                "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                theirs = manifest.protocol,
                ours = crate::PROTOCOL
            ));
        }
        if !valid_name(&manifest.name) {
            return Err(tr("插件名称（name）只能包含小写字母、数字、-、_").to_string());
        }
        if let Some(def) = &manifest.program {
            if !valid_name(&def.id) {
                return Err(tr("程序的编号（id）只能包含小写字母、数字、-、_").to_string());
            }
            // 会写进命令行：只收平常的字
            if let Some(bin) = def.bins.iter().find(|bin| !fr_core::program::bin_ok(bin)) {
                return Err(tf!("命令名（bins）无效，不能带路径：{bin}", bin));
            }
            def.resume
                .as_ref()
                .map_or(Ok(()), |resume| resume.check())?;
            def.args.as_ref().map_or(Ok(()), |args| args.check())?;
            def.config.as_ref().map_or(Ok(()), |one| one.check())?;
            check_icon("[program]", &def.icon)?;
            if !def.color.is_empty() && fr_core::program::hue_of(&def.color).is_none() {
                return Err(tf!(
                    "颜色（color）的写法应为 #6950ef：{color}",
                    color = def.color
                ));
            }
            if !def.newline.trim().is_empty() {
                fr_core::keys::bytes(&def.newline, false).map_err(|err| err.to_string())?;
            }
        }
        check_heads(&manifest.heads())?;
        if let Some(mcp) = manifest.carry().and_then(|carry| carry.mcp.as_ref())
            && (mcp.flag.is_empty() == mcp.file.is_empty())
        {
            return Err(tr("carry 的 mcp 须在 flag 和 file 中填写一项").to_string());
        }
        for mcp in &manifest.mcp {
            let url = fr_core::mcp::origin(&mcp.url).is_some();
            if mcp.run.is_empty() == mcp.url.is_empty() || !(mcp.url.is_empty() || url) {
                return Err(tf!(
                    "[[mcp]] {id} 须填写 run，或以 http:// 或 https:// 开头的 url",
                    id = mcp.id
                ));
            }
        }
        for skill in &manifest.skill {
            if !inside(&skill.dir) {
                return Err(tf!(
                    "[[skill]] {id} 的 dir 须为插件目录中的目录",
                    id = skill.id
                ));
            }
        }
        if let Some(one) = manifest.catalog.iter().find(|one| one.kinds.is_empty()) {
            return Err(tf!(
                "[[catalog]] {id} 的 kinds 须填写 skill、mcp 中的至少一项",
                id = one.id
            ));
        }
        manifest.uses.as_ref().map_or(Ok(()), Uses::check)?;
        for hosts in &manifest.hosts {
            fr_core::form::check_fields(&hosts.fields)?;
        }
        for reach in &manifest.reach {
            fr_core::form::check_fields(&reach.fields)?;
            // 填的跟着主机名单走，各端都看得到
            let secret = |field: &&fr_core::form::Field| field.kind == fr_core::form::Kind::Secret;
            if let Some(field) = reach.fields.iter().find(secret) {
                return Err(tf!("接入方式的字段不能为 secret：{id}", id = field.id));
            }
        }
        for connect in &manifest.connect {
            fr_core::form::check_fields(&connect.fields)?;
            fr_core::connect::check(&connect.way(), &connect.fields)
                .map_err(|said| format!("[[connect]] {}：{said}", connect.id))?;
        }
        for link in &manifest.link {
            link.check(&manifest.settings)?;
        }
        for shell in &manifest.shell {
            (shell.rule.check()).map_err(|err| format!("shell {}：{err}", shell.id))?;
        }
        for page in &manifest.page {
            page.check(&manifest.settings)?;
        }
        for forge in &manifest.forge {
            forge.rule.check(&forge.id)?;
            fr_core::form::check_fields(&forge.fields)?;
        }
        if let Some(panel) = manifest.panel.iter().find(|one| one.place != "session") {
            return Err(tf!("面板的 where 只能是 session：{id}", id = panel.id));
        }
        let ends = (manifest
            .preview
            .iter()
            .map(|one| (&one.id, &one.extensions)))
        .chain(manifest.files.iter().map(|one| (&one.id, &one.extensions)));
        for (id, extensions) in ends {
            if suffixes(extensions).is_empty() {
                return Err(tf!("未写明扩展名（extensions）：{id}", id));
            }
        }
        fr_core::form::check_fields(&manifest.settings)?;
        for channel in &manifest.notify {
            fr_core::form::check_fields(&channel.fields)?;
        }
        let shared = (manifest.trigger.iter().map(|one| ("trigger", &one.fields)))
            .chain(manifest.job.iter().map(|one| ("job", &one.fields)))
            .chain(manifest.runner.iter().map(|one| ("runner", &one.fields)))
            .chain(manifest.step.iter().map(|one| ("step", &one.fields)));
        for (kind, fields) in shared {
            fr_core::form::check_fields(fields)?;
            // 填的随任务、预设发给各端，藏不住
            let secret = |field: &&fr_core::form::Field| field.kind == fr_core::form::Kind::Secret;
            if let Some(field) = fields.iter().find(secret) {
                return Err(tf!(
                    "{kind}的字段不能为 secret，请写成插件的设置（[[setting]]）：{id}",
                    kind = fr_core::offers::label(kind),
                    id = field.id
                ));
            }
        }
        if let Some(step) = manifest.step.iter().find(|step| step.when.is_empty()) {
            return Err(tf!(
                "任务步骤的 when 至少写一个（before、after）：{id}",
                id = step.id
            ));
        }
        for (at, command) in manifest.command.iter().enumerate() {
            if command.wheres.is_empty() {
                return Err(tf!("命令的 where 至少写一个：{id}", id = command.id));
            }
            if (command.slash).contains(|c: char| c.is_whitespace() || c == '/' || c == ':') {
                return Err(tf!(
                    "命令的 slash 不能包含空格、/ 和冒号：{id}",
                    id = command.id
                ));
            }
            // 同一台主机、同一端看得到两条一样的，后一条打不出来
            let typed = command.typed();
            let taken = |one: &CommandDef| {
                one.typed().eq_ignore_ascii_case(&typed)
                    && overlap(&one.os, &command.os)
                    && overlap(&one.clients, &command.clients)
            };
            if !typed.is_empty() && manifest.command[..at].iter().any(taken) {
                return Err(tf!("命令的 slash 重复：{id}", id = command.id));
            }
        }
        for format in &manifest.export {
            let extension = &format.extension;
            if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(tf!(
                    "导出格式的扩展名（extension）只能包含字母、数字：{id}",
                    id = format.id
                ));
            }
        }
        for kind in &manifest.events.subscribe {
            let known = match kind.split_once('/') {
                // 自己报的不能自己订：会来回叫
                Some((plugin, id)) => {
                    valid_name(plugin) && valid_name(id) && plugin != manifest.name
                }
                None => {
                    fr_core::notice::TOLD.contains(&kind.as_str())
                        || fr_core::notice::Kind::by_id(kind).is_some()
                }
            };
            if !known {
                return Err(tf!("无法订阅 {kind}：没有此类事件，或由插件自己发出", kind));
            }
            if kind == fr_core::notice::MEMORY && manifest.grant.memory == Access::None {
                return Err(tr("订阅 memory 须在 [grant] 中填写 memory").to_string());
            }
        }
        if let Some(agent) = &manifest.agent {
            if agent.program.is_empty() {
                return Err(tr("未写明用于哪个程序（for）").to_string());
            }
            let mut seen = Vec::new();
            for group in &agent.groups {
                if seen.contains(&group.id) {
                    return Err(tf!("组重复：{id}", id = group.id.id()));
                }
                seen.push(group.id);
                version::check(&group.ranges)?;
                let mut ids: Vec<&str> = Vec::new();
                for feature in &group.features {
                    if ids.contains(&feature.id.as_str()) {
                        return Err(tf!("功能点重复：{id}", id = feature.id));
                    }
                    ids.push(&feature.id);
                    version::check(&feature.ranges)?;
                    if feature.by == By::Default
                        && !feature.turns()
                        && !DEFAULTS.contains(&feature.id.as_str())
                    {
                        return Err(tf!("功能点没有默认做法：{id}", id = feature.id));
                    }
                }
            }
        }
        manifest.unknown = (toml::from_str::<toml::Table>(text).into_iter().flatten())
            .filter(|(key, value)| {
                let tables = (value.as_array())
                    .is_some_and(|list| !list.is_empty() && list.iter().all(toml::Value::is_table));
                tables && !KINDS.contains(&key.as_str())
            })
            .map(|(key, _)| key)
            .collect();
        // 给新版写的位置：别的几处照样能用，一处都不认得的整条不要
        let lost = (manifest.command.iter()).filter(|one| one.known().is_empty());
        let lost: Vec<String> = lost.map(|one| format!("command/{}", one.id)).collect();
        manifest.unknown.extend(lost);
        Ok(manifest)
    }

    /// 做哪家程序；只写了定义、没有代码的（`[program]`）是它定义的那家。编号照清单里写的。
    pub fn program(&self) -> Option<&str> {
        let agent = self.agent.as_ref().map(|agent| agent.program.as_str());
        agent.or(self.program.as_ref().map(|def| def.id.as_str()))
    }

    /// 写明了怎么运行，或者用不着运行：只写了 AI 程序的定义、shell、带网址的链接、只能打开网页的托管平台、MCP 服务、
    /// 技能的，都是 kuaid 和各端照清单做的。
    pub fn runnable(&self) -> bool {
        let links = self.link.iter().filter(|link| !link.url.is_empty());
        let forges = self.forge.iter().filter(|one| one.rule.features.is_empty());
        let declared = Manifest {
            shell: self.shell.clone(),
            link: links.cloned().collect(),
            forge: forges.cloned().collect(),
            settings: self.settings.clone(),
            mcp: self.mcp.clone(),
            skill: self.skill.clone(),
            program: self.program.clone().filter(|_| self.agent.is_none()),
            unknown: self.unknown.clone(),
            protocol: self.protocol,
            name: self.name.clone(),
            version: self.version.clone(),
            about: self.about.clone(),
            about_en: self.about_en.clone(),
            needs: self.needs.clone(),
            needs_en: self.needs_en.clone(),
            uses: self.uses.clone(),
            ..Manifest::default()
        };
        let some = !(self.shell.is_empty() && self.link.is_empty() && self.forge.is_empty())
            || !(self.mcp.is_empty() && self.skill.is_empty())
            || self.program.is_some();
        !self.run.is_empty() || (some && *self == declared)
    }

    /// 它带来的各样，这种系统的主机上有的。`icon` 照文件名（相对插件的目录）读出图标的 SVG。
    pub fn offers(&self, icon: impl Fn(&str) -> String) -> Vec<Offer> {
        (self.every(icon).into_iter())
            .filter(|(os, _)| fits(os))
            .map(|(_, offer)| offer)
            .collect()
    }

    /// 插件库里 `name` 目录的清单写成的那一项。照别的版本的协议写的，只读得出名称、版本、介绍。
    pub fn shelved(name: &str, text: &str) -> Result<Item, String> {
        let head: Shelved = cells::from_toml(text)?;
        if head.name != name {
            return Err(tf!(
                "插件的名称（{manifest}）与目录名（{dir}）不一致",
                manifest = head.name.as_str(),
                dir = name
            ));
        }
        if head.protocol != crate::PROTOCOL {
            return Ok(Item {
                name: head.name,
                version: head.version,
                about: head.about,
                about_en: head.about_en,
                protocol: head.protocol,
                ..Item::default()
            });
        }
        let manifest = Manifest::parse(text)?;
        match manifest.runnable() {
            true => Ok(manifest.listed()),
            false => Err(tr("清单未写明如何运行（run）").to_string()),
        }
    }

    /// 插件库里写的那几样：不照这台主机的系统筛，不认得的种类也列。
    pub fn listed(&self) -> Item {
        let every = self.every(|_| String::new());
        let program = self.program().map(|id| {
            let own = self.program.as_ref().filter(|def| def.id == id);
            let name = own.map_or_else(
                || fr_core::plugins::program_name(id),
                |def| def.name.clone(),
            );
            Given {
                kind: "agent".to_string(),
                name,
                name_en: String::new(),
            }
        });
        let offers = every.iter().map(|(_, offer)| Given {
            kind: offer.what.kind().to_string(),
            name: offer.name.clone(),
            name_en: offer.name_en.clone(),
        });
        let unknown = (self.unknown.iter())
            .filter(|kind| !kind.contains('/'))
            .map(|kind| Given {
                kind: kind.clone(),
                ..Given::default()
            });
        // 有一样不挑的，整个插件就不挑
        let mut os: Vec<String> = Vec::new();
        let mut clients: Vec<String> = Vec::new();
        for (on, offer) in &every {
            os.extend(on.iter().map(|os| os.id().to_string()));
            clients.extend(offer.clients.iter().map(|one| one.id().to_string()));
        }
        let groups = (self.agent.iter()).flat_map(|agent| agent.groups.iter().map(|one| &one.os));
        os.extend((groups.clone().flatten()).map(|os| os.id().to_string()));
        if every.iter().any(|(os, _)| os.is_empty()) || groups.clone().any(|os| os.is_empty()) {
            os.clear();
        }
        if program.is_some() || every.iter().any(|(_, offer)| offer.clients.is_empty()) {
            clients.clear();
        }
        for all in [&mut os, &mut clients] {
            all.sort();
            all.dedup();
        }
        Item {
            name: self.name.clone(),
            version: self.version.clone(),
            about: self.about.clone(),
            about_en: self.about_en.clone(),
            protocol: self.protocol,
            offers: program.into_iter().chain(offers).chain(unknown).collect(),
            os,
            clients,
            needs: self.needs.clone(),
            needs_en: self.needs_en.clone(),
            uses: self.uses.clone(),
            grant: self.grant.clone(),
            events: self.events.subscribe.clone(),
            resident: self.resident,
            declared: self.run.is_empty() && self.mcp.iter().all(|one| one.run.is_empty()),
            shells: self.shell.iter().map(|one| one.rule.clone()).collect(),
            ..Item::default()
        }
    }

    /// 它带来的各样，和各在哪几种系统上有（空的是都有）。
    fn every(&self, icon: impl Fn(&str) -> String) -> Vec<(Vec<Os>, Offer)> {
        let mut all = Vec::new();
        let mut add = |head: Head, fields: &[fr_core::form::Field], what: What| {
            let offer = Offer {
                plugin: self.name.clone(),
                id: head.id.clone(),
                name: head.name.to_string(),
                name_en: head.name_en.to_string(),
                icon: match head.icon {
                    "" => String::new(),
                    file => icon(file),
                },
                clients: head.clients.to_vec(),
                fields: fields.to_vec(),
                builtin: false,
                what,
            };
            all.push((head.os.to_vec(), offer));
        };
        for one in &self.preview {
            let extensions = suffixes(&one.extensions);
            let first = one.first;
            add(one.head(), &[], What::Preview { extensions, first });
        }
        for one in &self.notify {
            add(one.head(), &one.fields, What::Notify {});
        }
        for one in &self.trigger {
            add(one.head(), &one.fields, What::Trigger {});
        }
        for one in &self.job {
            add(one.head(), &one.fields, What::Job {});
        }
        for one in &self.step {
            let when = one.when.clone();
            add(one.head(), &one.fields, What::Step { when });
        }
        for one in &self.runner {
            add(one.head(), &one.fields, What::Runner {});
        }
        for one in &self.notice {
            let default = one.default;
            add(one.head(), &[], What::Notice { default });
        }
        for one in &self.export {
            let extension = one.extension.clone();
            add(one.head(), &[], What::Export { extension });
        }
        for one in &self.command {
            let (wheres, slash) = (one.known(), one.typed());
            if !wheres.is_empty() {
                add(one.head(), &[], What::Command { wheres, slash });
            }
        }
        for one in &self.files {
            let extensions = suffixes(&one.extensions);
            add(one.head(), &[], What::Files { extensions });
        }
        for one in &self.hosts {
            add(one.head(), &one.fields, What::Hosts {});
        }
        for one in &self.reach {
            add(one.head(), &one.fields, What::Reach {});
        }
        for one in &self.connect {
            add(one.head(), &one.fields, What::Connect(one.way()));
        }
        for one in &self.link {
            let what = What::Link {
                pattern: one.pattern.clone(),
                url: one.url.clone(),
                programs: one.programs.clone(),
            };
            add(one.head(), &[], what);
        }
        for one in &self.mention {
            add(one.head(), &[], What::Mention {});
        }
        for one in &self.secret {
            add(one.head(), &[], What::Secret {});
        }
        for one in &self.shell {
            add(one.head(), &[], What::Shell(one.rule.clone()));
        }
        for one in &self.page {
            add(one.head(), &[], What::Page { bar: one.bar });
        }
        for one in &self.panel {
            let place = one.place.clone();
            add(one.head(), &[], What::Panel { place });
        }
        for one in &self.forge {
            add(one.head(), &one.fields, What::Forge(one.rule.clone()));
        }
        for one in &self.mcp {
            let at = match one.url.is_empty() {
                true => one.run.join(" "),
                false => one.url.clone(),
            };
            add(one.head(), &[], What::Mcp { at });
        }
        for one in &self.skill {
            add(one.head(), &[], What::Skill {});
        }
        for one in &self.catalog {
            let has = one.kinds.clone();
            add(one.head(), &[], What::Catalog { has });
        }
        for one in &self.context {
            add(one.head(), &[], What::Context {});
        }
        all
    }

    /// 照清单写的，kuaid 会问插件哪几个方法：`(清单里的哪一段, 方法)`。可以不接的不在里面（`connect.test`、
    /// `runner.done`、`trigger.unwatch`、页面的 `view.select` 和 `view.action`）。
    pub fn asks(&self) -> Vec<(String, String)> {
        let mut all = Vec::new();
        let mut add = |place: String, methods: &[&str]| {
            all.extend((methods.iter()).map(|method| (place.clone(), method.to_string())));
        };
        for head in self.heads() {
            let methods: &[&str] = match head.kind {
                "notify" => &["notify.send"],
                "trigger" => &["trigger.watch"],
                "job" => &["job.plan"],
                "step" => &["step.run"],
                "runner" => &["runner.wrap"],
                "export" => &["export.render"],
                "command" => &["command.run"],
                "preview" => &["preview.open"],
                "files" => &["files.open", "files.list", "files.stat", "files.get"],
                "hosts" => &["hosts.list"],
                "reach" => &["reach.command"],
                "connect" => &["connect.open"],
                "mention" => &["mention.list"],
                "secret" => &["secret.get"],
                "catalog" => &["catalog.search"],
                "context" => &["context.open"],
                "page" | "panel" => &["view.open"],
                _ => &[],
            };
            add(format!("[[{}]] {}", head.kind, head.id), methods);
        }
        for link in self.link.iter().filter(|link| link.url.is_empty()) {
            add(format!("[[link]] {}", link.id), &["link.open"]);
        }
        for forge in (self.forge.iter()).filter(|one| !one.rule.features.is_empty()) {
            let place = format!("[[forge]] {}", forge.id);
            for feature in &forge.rule.features {
                add(place.clone(), &[&format!("forge.{feature}")]);
            }
            add(place, &["forge.test"]);
        }
        let views = self.connect.iter().flat_map(|one| &one.views);
        if views.into_iter().any(|view| *view == View::Files) {
            add(
                "[[connect]] views".into(),
                &["files.list", "files.stat", "files.get"],
            );
        }
        if !self.events.subscribe.is_empty() {
            add("[events]".into(), &["events.push"]);
        }
        for group in self.agent.iter().flat_map(|agent| &agent.groups) {
            for feature in group.features.iter().filter(|one| one.by == By::Plugin) {
                let method = match feature.id.as_str() {
                    "records" => "records.read",
                    "carry" => "carry.apply",
                    // 按键、开面板换的由 kuaid 做
                    one if one.starts_with("option:") => match feature.turns() {
                        true => continue,
                        false => "option.set",
                    },
                    one if group.id.features().contains(&one) => one,
                    _ => continue,
                };
                add(format!("[agent] {}", feature.id), &[method]);
            }
        }
        let asked = |fields: &[fr_core::form::Field]| fields.iter().any(|field| field.source);
        let fields = (self.notify.iter().map(|one| &one.fields))
            .chain(self.trigger.iter().map(|one| &one.fields))
            .chain(self.job.iter().map(|one| &one.fields))
            .chain(self.step.iter().map(|one| &one.fields))
            .chain(self.runner.iter().map(|one| &one.fields))
            .chain(self.hosts.iter().map(|one| &one.fields))
            .chain(self.reach.iter().map(|one| &one.fields))
            .chain(self.connect.iter().map(|one| &one.fields))
            .chain(self.forge.iter().map(|one| &one.fields))
            .chain([&self.settings]);
        if fields.into_iter().any(|fields| asked(fields)) {
            add("source = true".into(), &["field.options"]);
        }
        all
    }

    /// 清单里写了而没人看的：键（[`crate::unread`]）、没有的功能点。多半是写错了名字。读清单时不因为它们报错
    /// （给新版写的清单在旧版上还能用），`kuai plugin check` 提出来。
    pub fn unread(text: &str) -> Vec<String> {
        let mut found = (toml::from_str::<serde_json::Value>(text).ok())
            .and_then(|value| crate::unread::unread::<Manifest>(&value).ok())
            .unwrap_or_default();
        let manifest: Manifest = cells::from_toml(text).unwrap_or_default();
        for (at, command) in manifest.command.iter().enumerate() {
            let known = command.known();
            for one in command.wheres.iter().filter(|one| !known.contains(one)) {
                found.push(format!("command[{at}].where = {one}"));
            }
            if !command.slash.is_empty() && command.typed().is_empty() {
                found.push(format!("command[{at}].slash"));
            }
        }
        let groups = manifest.agent.map(|agent| agent.groups);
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

    /// 认画面时要不要颜色（[`Feature::colors`]）。
    pub fn colors(&self) -> bool {
        (self.agent.iter().flat_map(|agent| &agent.groups))
            .filter(|def| def.id == Group::Screen)
            .any(|def| (def.features.iter()).any(|one| one.id == "view" && one.colors))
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

    #[test]
    fn 各种的公共部分都列得出来() {
        let text: String = (KINDS.iter())
            .map(|kind| format!("[[{kind}]]\nid = \"a\"\n"))
            .collect();
        let head = "protocol = 4\nname = \"a\"\nversion = \"1\"\n";
        let manifest: Manifest = cells::from_toml(&format!("{head}{text}")).unwrap();
        let mut kinds: Vec<&str> = manifest.heads().iter().map(|head| head.kind).collect();
        // 设置不是一种功能点
        kinds.push("setting");
        kinds.sort();
        let mut known = KINDS.to_vec();
        known.sort();
        assert_eq!(kinds, known);
    }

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
    fn 认画面要不要颜色_只看认画面那一项() {
        assert!(!Manifest::parse(TEXT).unwrap().colors());
        let asks = TEXT.replace(r#"{ id = "view" }"#, r#"{ id = "view", colors = true }"#);
        assert!(Manifest::parse(&asks).unwrap().colors());
        // 写在别处的不算
        let aside = TEXT.replace(
            r#"{ id = "option:model" }"#,
            r#"{ id = "option:model", colors = true }"#,
        );
        assert!(!Manifest::parse(&aside).unwrap().colors());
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
        // 会改屏幕的：写明是哪一项。换行、制表符可以有
        let said = |from: &str, to: &str| Manifest::parse(&TEXT.replace(from, to)).err();
        let sly = said("\"node\"", r#""node\u001b[1A\u001b[2K""#).unwrap();
        assert!(sly.starts_with("run "), "{sly}");
        let command = format!("{TEXT}\n[[command]]\nid = \"a\"\nname = \"好\\r坏\"\n");
        let sly = Manifest::parse(&command).unwrap_err();
        assert!(sly.starts_with("command.name "), "{sly}");
        assert_eq!(said("20 以上", r"20\n\t以上"), None);
        // 自带的程序：几张小表各自查
        let program = |more: &str| {
            let text = format!("{TEXT}\n[program]\nid = \"pi\"\nname = \"pi\"\n{more}");
            Manifest::parse(&text)
        };
        let good = r#"config = { env = "PI_DIR", dir = ".pi/agent", files = ["settings.json"] }"#;
        let good = program(good).unwrap();
        let config = good.program.unwrap().config.unwrap();
        assert_eq!((&*config.env, &*config.dir), ("PI_DIR", ".pi/agent"));
        for more in [
            r#"config = { env = "PI DIR", dir = ".pi/agent" }"#,
            r#"config = { env = "PI_DIR", dir = "~/.pi" }"#,
            r#"config = { env = "PI_DIR", dir = ".pi", files = ["../x"] }"#,
            r#"config = { env = "PI_DIR" }"#,
            r#"resume = { drop = ["-c"] }"#,
            r#"args = { model = "" }"#,
            r#"icon = "../pi.svg""#,
            r#"icon = "pi.png""#,
            r#"color = "blue""#,
            r#"bins = ["pi", "bin/pi"]"#,
            r#"bins = ["pi;x"]"#,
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
    fn 会用到什么_类型不对的装不上_不认得的键找得出来() {
        let with = |uses: &str| format!("{TEXT}\n{uses}\n");
        let good = with("[uses]\nnet = [\"*\"]\nrun = [\"git\"]");
        let manifest = Manifest::parse(&good).unwrap();
        assert_eq!(manifest.uses.as_ref().unwrap().run, ["git"]);
        assert_eq!(manifest.listed().uses, manifest.uses);
        assert!(Manifest::unread(&good).is_empty());
        // 一样都不用、没有声明不是一回事
        assert_eq!(
            Manifest::parse(&with("[uses]")).unwrap().uses,
            Some(Uses::default())
        );
        assert_eq!(Manifest::parse(TEXT).unwrap().uses, None);
        for wrong in [
            "[uses]\nnet = \"a.b\"",
            "[uses]\nrun = [1]",
            "[uses]\nnet = [\"https://a.b\"]",
        ] {
            assert!(Manifest::parse(&with(wrong)).is_err(), "{wrong}");
        }
        assert!(Manifest::parse(&format!("uses = [\"git\"]\n{TEXT}")).is_err());
        assert_eq!(
            Manifest::unread(&with("[uses]\nnets = [\"a.b\"]")),
            ["uses.nets"]
        );
    }

    #[test]
    fn 只写了程序定义的_不用写怎么运行() {
        let text = |more: &str| {
            format!(
                "protocol = 4\nname = \"aide-agent\"\nversion = \"0.1.0\"\n[program]\nid = \"aide\"\n\
                 name = \"Aide\"\nbins = [\"aide\"]\nicon = \"icon.svg\"\ncolor = \"#6950ef\"\n{more}"
            )
        };
        let only = Manifest::parse(&text("resume = { last = \"-c\" }\n")).unwrap();
        assert!(only.runnable(), "{only:?}");
        assert_eq!(only.program(), Some("aide"));
        // 做一组的要有代码
        let group = "[agent]\nfor = \"aide\"\n[[agent.group]]\nid = \"session\"\nfeatures = [{ id = \"caps\" }]\n";
        assert!(!Manifest::parse(&text(group)).unwrap().runnable());
    }

    #[test]
    fn 只声明的不用写怎么运行() {
        let parse = |rest: &str| {
            let text = format!("protocol = 4\nname = 'x'\nversion = '1'\n{rest}");
            Manifest::parse(&text).unwrap()
        };
        let shell = "[[shell]]\nid = 'nu'\nbins = ['nu']\n";
        let link = |url: &str| format!("[[link]]\nid = 'a'\npattern = 'x'\n{url}\n");
        let web = link("url = 'https://a.example'");
        assert!(parse(shell).runnable());
        let mcp = "[[mcp]]\nid = 'm'\nname = 'M'\nrun = ['node', 'm.js']\n";
        assert!(parse(mcp).runnable());
        assert!(parse(&format!("{shell}{web}[[setting]]\nid = 'b'\n")).runnable());
        assert!(!parse("").runnable());
        assert!(!parse(&link("")).runnable());
        assert!(!parse(&format!("resident = true\n{shell}")).runnable());
        assert!(!parse(&format!("{shell}[[mention]]\nid = 'm'\n")).runnable());
        assert!(parse("run = ['x']").runnable());
        // 托管平台：只写网址的不用运行，要读合并请求的要
        let forge =
            |more: &str| format!("[[forge]]\nid = 'g'\ncommit = '{{web}}/c/{{id}}'\n{more}\n");
        assert!(parse(&forge("")).runnable());
        assert!(!parse(&forge("features = ['requests']")).runnable());
    }

    #[test]
    fn 各种编号照一个规矩查_触发器的字段不许是密码类() {
        let with = |more: &str| Manifest::parse(&format!("{TEXT}\n{more}"));
        for (kind, more) in [
            ("notify", ""),
            ("notice", ""),
            ("trigger", ""),
            ("job", ""),
            ("step", "when = [\"after\"]"),
            ("runner", ""),
            ("command", "where = [\"repo\"]"),
            ("export", "extension = \"html\""),
            ("files", "extensions = [\"zip\"]"),
            ("hosts", ""),
            ("preview", "extensions = [\"docx\"]"),
            ("reach", ""),
            ("link", "pattern = 'x'"),
            ("mention", ""),
            ("secret", ""),
            ("catalog", "kinds = ['mcp']"),
            ("context", ""),
            ("shell", "bins = ['x']"),
            ("page", ""),
            ("panel", "where = \"session\""),
            ("forge", "commit = \"{web}/commit/{id}\""),
        ] {
            let one = |id: &str| format!("[[{kind}]]\nid = \"{id}\"\n{more}\n");
            assert!(with(&one("a")).is_ok(), "{kind}");
            assert!(with(&one("")).is_err(), "{kind}");
            assert!(with(&one("a/b")).is_err(), "{kind}");
            assert!(with(&(one("a") + &one("a"))).is_err(), "{kind}");
        }
        // 没写放在哪的两边都能放
        let step = |more: &str| with(&format!("[[step]]\nid = \"a\"\n{more}"));
        assert_eq!(step("").unwrap().step[0].when, both());
        assert!(step("when = []").is_err() && step("when = [\"later\"]").is_err());
        assert!(with("[[command]]\nid = \"a\"\nwhere = []").is_err());
        assert!(with("[[panel]]\nid = \"a\"").is_err());
        // 名字让用户定的：要有这个文字的设置
        let page = "[[page]]\nid = \"a\"\nname_from = \"title\"\n";
        let setting = |kind: &str| format!("[[setting]]\nid = \"title\"\nkind = \"{kind}\"\n");
        assert!(with(page).is_err());
        assert!(with(&format!("{page}{}", setting("bool"))).is_err());
        assert!(with(&format!("{page}{}", setting("text"))).is_ok());
        assert!(with("[[export]]\nid = \"a\"\nextension = \".html\"").is_err());
        assert!(with("[[files]]\nid = \"a\"\nextensions = [\".\"]").is_err());
        // 图标只能是插件目录里的 SVG
        let icon = |file: &str| with(&format!("[[hosts]]\nid = \"a\"\nicon = '{file}'"));
        assert!(icon("icons/a.svg").is_ok());
        for bad in [
            "a.png",
            "../a.svg",
            "/etc/a.svg",
            r"C:\a.svg",
            r"..\a.svg",
            r"\\server\share\a.svg",
            "//server/share/a.svg",
        ] {
            assert!(icon(bad).is_err(), "{bad}");
        }
        let field = |kind: &str| {
            with(&format!(
                "[[trigger]]\nid = \"a\"\n[[trigger.field]]\nid = \"b\"\nkind = \"{kind}\""
            ))
        };
        assert!(field("text").is_ok() && field("secret").is_err());
    }

    #[test]
    fn 带来的各样排成一个列表_系统不对的不列_不认得的种类记下来() {
        let more = r#"
[[command]]
id = "link"
name = "复制链接"
name_en = "Copy link"
where = ["file"]
clients = ["desktop", "web"]
icon = "link.svg"

[[files]]
id = "zip"
extensions = [".ZIP", "tar.gz"]

[[hosts]]
id = "none"
os = []

[[later]]
id = "x"
"#;
        let manifest = Manifest::parse(&format!("{TEXT}\n{more}")).unwrap();
        assert_eq!(manifest.unknown, ["later"]);
        let offers = manifest.offers(|file| format!("<svg {file}>"));
        let kinds: Vec<&str> = offers.iter().map(|one| one.what.kind()).collect();
        assert_eq!(kinds, ["command", "files", "hosts"]);
        assert_eq!(offers[0].key(), "pi-screen-fix/link");
        assert_eq!(offers[0].icon, "<svg link.svg>");
        assert!(offers[0].fits(Client::Web) && !offers[0].fits(Client::Mobile));
        assert_eq!(
            offers[1].what,
            What::Files {
                extensions: vec!["zip".into(), "tar.gz".into()]
            }
        );
        let other = if cfg!(windows) { "linux" } else { "windows" };
        let gone = more.replace("os = []", &format!("os = [\"{other}\"]"));
        let manifest = Manifest::parse(&format!("{TEXT}\n{gone}")).unwrap();
        assert_eq!(manifest.offers(|_| String::new()).len(), 2);
    }

    #[test]
    fn 命令的位置_不认得的不挡着装() {
        let with = |more: &str| {
            format!(
                "{TEXT}\n[[command]]\nid = \"one\"\n{more}\n[[command]]\nid = \"two\"\nwhere = [\"later\"]\n"
            )
        };
        let text = with("where = [\"file\", \"input\", \"chat\"]\nslash = \"note\"");
        let manifest = Manifest::parse(&text).unwrap();
        // 一处都不认得的整条不要，启用时写明
        assert_eq!(manifest.unknown, ["command/two"]);
        let offers = manifest.offers(|_| String::new());
        let what = |slash: &str, wheres: &[&str]| What::Command {
            wheres: wheres.iter().map(|one| one.to_string()).collect(),
            slash: slash.to_string(),
        };
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].what, what("note", &["file", "input"]));
        assert_eq!(
            Manifest::unread(&text),
            ["command[0].where = chat", "command[1].where = later"]
        );
        // 不写 slash 用编号；不放在输入框里的写了也没用
        let first = |more: &str| {
            Manifest::parse(&with(more)).map(|one| one.offers(|_| String::new()).remove(0).what)
        };
        assert_eq!(first("where = [\"input\"]"), Ok(what("one", &["input"])));
        let text = with("where = [\"file\"]\nslash = \"note\"");
        assert!(Manifest::unread(&text).contains(&"command[0].slash".to_string()));
        for bad in [
            "where = []",
            "where = [\"input\"]\nslash = \"a b\"",
            "where = [\"input\"]\nslash = \"/a\"",
        ] {
            assert!(first(bad).is_err(), "{bad}");
        }
        // 打的一样的只能有一条；不会同时看得到的不算
        let twice = |os: &str| {
            let more = format!("where = [\"input\"]\nslash = \"Two\"\n{os}");
            let text = with(&more).replace(
                "where = [\"later\"]",
                "where = [\"input\"]\nos = [\"linux\"]",
            );
            Manifest::parse(&text).is_err()
        };
        assert!(twice("") && twice("os = [\"linux\"]") && !twice("os = [\"windows\"]"));
    }

    #[test]
    fn 链接的正则和网址装的时候就查() {
        let with = |pattern: &str, url: &str| {
            Manifest::parse(&format!(
                "{TEXT}\n[[link]]\nid = \"a\"\npattern = '{pattern}'\nurl = \"{url}\"\n\
                 [[setting]]\nid = \"base\"\n[[setting]]\nid = \"token\"\nkind = \"secret\""
            ))
        };
        for url in [
            "",
            "https://x.dev/{0}?q={1}",
            "{base}/{1}",
            "{web}/issues/{1}",
        ] {
            assert!(with(r"#(\d+)", url).is_ok(), "{url}");
        }
        for url in [
            "https://x.dev/{2}",
            "https://x.dev/{token}",
            "https://x.dev/{home}",
            "ftp://x.dev/{1}",
            "/browse/{1}",
            "https://",
        ] {
            assert!(with(r"#(\d+)", url).is_err(), "{url}");
        }
        for pattern in ["(", "", "a*"] {
            assert!(with(pattern, "").is_err(), "{pattern}");
        }
    }

    #[test]
    fn 托管平台的模板和能做的事装的时候就查() {
        let with = |more: &str| Manifest::parse(&format!("{TEXT}\n[[forge]]\nid = \"a\"\n{more}"));
        let good = with(
            "hosts = [\"git.example.com\"]\nnew = \"{web}/new?from={source}&to={target}\"\n\
             features = [\"create\"]\n[[forge.field]]\nid = \"token\"\nkind = \"secret\"",
        )
        .unwrap();
        let offers = good.offers(|_| String::new());
        assert!(matches!(&offers[0].what, What::Forge(def) if def.hosts == ["git.example.com"]));
        assert_eq!(offers[0].fields.len(), 1);
        for bad in [
            "commit = \"{web}/{sha}\"",
            "hosts = [\"https://git.example.com\"]",
            "features = [\"merge\"]",
            "[[forge.field]]\nid = \"\"",
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 列着的种类都真有人读() {
        for kind in KINDS {
            let text = format!("{TEXT}\n[[{kind}]]\nid = \"a\"\n");
            assert!(
                !Manifest::unread(&text).iter().any(|one| one == kind),
                "{kind}"
            );
        }
    }

    #[test]
    fn 通知类型_默认勾不勾_订别家的可以订自己的不行() {
        let with = |more: &str| Manifest::parse(&format!("{TEXT}\n{more}"));
        let good = with("[[notice]]\nid = \"low\"\nname = \"磁盘将满\"\ndefault = true");
        assert!(good.unwrap().notice[0].default);
        assert!(with("[events]\nsubscribe = [\"ask\", \"session\", \"disk-watch/low\"]").is_ok());
        assert!(with("[events]\nsubscribe = [\"pi-screen-fix/low\"]").is_err());
        assert!(with("[events]\nsubscribe = [\"plugin\"]").is_err());
        assert!(with("[events]\nsubscribe = [\"session.start\", \"mcp_login\"]").is_ok());
        // 看得到记忆的才订得了
        assert!(with("[events]\nsubscribe = [\"memory\"]").is_err());
        assert!(with("[events]\nsubscribe = [\"memory\"]\n[grant]\nmemory = \"read\"").is_ok());
        assert!(with("[[catalog]]\nid = \"a\"").is_err());
    }
}
