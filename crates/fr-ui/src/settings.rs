//! 设置：服务器列表、各个工作区开着的标签页、语言、主题和窗口位置。
//!
//! 存在 `%APPDATA%\kuai\settings.json`，不存密码（服务器的密码、私钥口令在系统的凭据管理器里，
//! 见 `secrets`）。环境变量 FR_SETTINGS 可以指定别的文件（测试用）。
//!
//! 仓库列表和工作区（名字、有哪些仓库）1.14 起不在这里，保存在各台电脑上，见 `machines`。

use fr_core::tf;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result};
use fr_core::i18n::{Language, tr};
use fr_core::program::Program;
use fr_front::store::StoreLayout;
use serde::{Deserialize, Serialize};

use crate::machines::WorkspaceKey;

fn default_light_theme() -> String {
    "light".into()
}

fn default_dark_theme() -> String {
    "dark".into()
}

fn default_auto_fetch() -> u32 {
    fr_core::fetch_state::AUTO_FETCH_DEFAULT
}

fn default_code_size() -> u8 {
    13
}

fn default_tab_width() -> u8 {
    4
}

/// 「代码字号」能选的范围
pub const CODE_SIZES: std::ops::RangeInclusive<u8> = 10..=24;

/// 界面字号能选的范围和默认值（正文多大，见 `fonts::apply`）
pub const UI_SIZES: std::ops::RangeInclusive<u8> = 11..=18;
pub const UI_SIZE: u8 = 13;

/// 对话视图的字号能选的范围（正文多大）
pub const CHAT_SIZES: std::ops::RangeInclusive<u8> = 12..=22;

fn default_ui_size() -> u8 {
    UI_SIZE
}

/// 「Tab 宽度」能选的
pub const TAB_WIDTHS: [u8; 3] = [2, 4, 8];

fn default_true() -> bool {
    true
}

/// 可以选的自动获取间隔（分钟）；0 是不自动获取。
pub use fr_core::fetch_state::AUTO_FETCH_CHOICES;

/// 各块的大小（逻辑像素），拖分隔条改的。没拖过的是空，按默认值或窗口大小算。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// 仓库页侧栏的宽度
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<f32>,
    /// 左栏收起了（会话、Git、文件三页共用）；展开时还是上面的宽度
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sidebar_collapsed: bool,
    /// 远程页左栏的宽度：只放导航和 SSH 终端，用不着别的页那么宽，单独记（见 `ssh::SIDE_DEFAULT`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_sidebar: Option<f32>,
    /// 本地修改里文件列表的宽度
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes_list: Option<f32>,
    /// 提交列表在上、详情在下：详情占两块总高的几成
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details_share: Option<f32>,
    /// 提交详情左边文件清单的宽度（「改动」「全部文件」共用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_files: Option<f32>,
    /// 提交详情「提交」一页左边说明的宽度
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_said: Option<f32>,
    /// 比较页左边一栏（提交、改动的文件）的宽度
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details_width: Option<f32>,
    /// 窗口窄、左栏自动藏起时手动展开了（只在这次运行里记着，窗口宽到不用自动藏起时清掉，
    /// 见 `repo::layout::side_hidden`）
    #[serde(skip)]
    pub narrow_open: bool,
    /// 会话页展开了详情面板（窗口宽时；默认收起，见 `term_overview::details`）。1.41 以前记的是
    /// 收起了（`details_hidden`，默认展开），读的时候忽略
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub details_shown: bool,
    // 1.3～1.6 还有 terminal_height（仓库页底下终端的高度）。1.7 起终端单独一页、占满，
    // 不再要它；旧设置文件里的这一项读的时候忽略，下次保存就没了。1.16 以前的 all_repos
    // （仓库页上「全部仓库」展开着）也一样，改成服务器页以后不要了
}

/// 一个仓库自己记的东西：起的名字、隐藏了哪些分支、最近用过的提交说明、在 Kuai 里删掉的分支。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoMemo {
    #[serde(flatten)]
    pub(crate) repo: RepoEntry,
    /// 自己起的名字（只改显示，目录不动）；没有就显示目录名
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// 提交列表里隐藏的引用，完整的名字（`refs/heads/…`、`refs/remotes/…`、`refs/tags/…`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_refs: Vec<String>,
    /// 最近用过的提交说明，新的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_messages: Vec<String>,
    /// 在 Kuai 里删掉的分支，新的在前。git 删分支会连它的 reflog 一起删，不记下来就不知道它原来
    /// 指向哪；「找回提交」里列出来，可以按原名恢复。只留 [`RepoMemo::KEEP_DELETED`] 秒
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted_branches: Vec<DeletedBranch>,
    /// 置顶的本地分支（名字），按置顶的先后：排在侧栏「分支」的最上面
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_branches: Vec<String>,
    /// 文件页左栏固定的目录（相对仓库根，`/` 分隔），按固定的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_dirs: Vec<String>,
    /// 提交图里把贮藏也画出来
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub graph_stashes: bool,
    /// 提交图只走第一父提交：只看主线，不看合并进来的分支上的提交
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_parent: bool,
    /// 合并请求看的是哪个远程的；空的照仓库定
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub forge_remote: String,
}

/// 删掉的一个分支：名字、删除时指向的提交、什么时候删的（Unix 秒）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedBranch {
    pub name: String,
    pub id: String,
    pub at: i64,
}

impl RepoMemo {
    /// 最多记几条提交说明
    pub(crate) const MAX_MESSAGES: usize = 10;
    /// 删掉的分支记多久：和 git 默认留不在分支上的 reflog 一样，30 天
    pub const KEEP_DELETED: i64 = 30 * 24 * 3600;
    /// 最多记几个删掉的分支
    pub(crate) const MAX_DELETED: usize = 100;

    pub(crate) fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.hidden_refs.is_empty()
            && self.recent_messages.is_empty()
            && self.deleted_branches.is_empty()
            && self.pinned_branches.is_empty()
            && self.pinned_dirs.is_empty()
            && !self.graph_stashes
            && !self.first_parent
            && self.forge_remote.is_empty()
    }

    /// 记下刚删掉的分支，顺便去掉过期的（`now` 是 Unix 秒）。
    pub fn remember_deleted(&mut self, name: &str, id: &str, now: i64) {
        self.deleted_branches
            .retain(|old| now - old.at < Self::KEEP_DELETED && !(old.name == name && old.id == id));
        self.deleted_branches.insert(
            0,
            DeletedBranch {
                name: name.to_string(),
                id: id.to_string(),
                at: now,
            },
        );
        self.deleted_branches.truncate(Self::MAX_DELETED);
    }

    /// 记下一条刚用过的提交说明：放到最前面，重复的去掉，多了去掉最旧的。
    pub fn remember_message(&mut self, message: &str) {
        let message = message.trim();
        if message.is_empty() {
            return;
        }
        self.recent_messages.retain(|m| m != message);
        self.recent_messages.insert(0, message.to_string());
        self.recent_messages.truncate(Self::MAX_MESSAGES);
    }
}

/// 一个工作区在这台电脑上记的东西：开着哪些标签页、选中哪个、固定的、刚关掉的（各台电脑各记各的，
/// 不同步）。工作区本身（名字、有哪些仓库）保存在它所在的那台电脑上，见 `machines`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct View {
    #[serde(flatten)]
    pub(crate) key: WorkspaceKey,
    /// 上次看到的工作区名字：连上它所在的电脑之前，标题栏上先显示它
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tabs: Vec<RepoEntry>,
    /// 选中的标签页：0 是仓库管理器，1 起是 `tabs` 里的
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) active: usize,
    /// 最近关掉的标签页，新的在后；重新打开了就从这里去掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) closed: Vec<RepoEntry>,
    /// 固定的标签页：排在最前面，没有关闭按钮，Ctrl+W 和中键也关不掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pinned: Vec<RepoEntry>,
    /// 最近一次切到这个工作区的时间（1970 年起的毫秒数）：连不上服务器时回到本机最近用的那个
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub(crate) used_at: u64,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

impl View {
    pub(crate) fn new(key: WorkspaceKey) -> View {
        View {
            key,
            ..View::default()
        }
    }

    /// 仓库移出了工作区：不再算刚关掉的、固定的。开着的标签页由调用方关。
    pub(crate) fn forget(&mut self, entry: &RepoEntry) {
        self.closed.retain(|e| e != entry);
        self.pinned.retain(|e| e != entry);
    }

    /// 固定的标签页排到最前面，各自内部的先后不变。选中的还是原来那个仓库。
    pub(crate) fn pinned_first(&mut self) {
        let current = self
            .active
            .checked_sub(1)
            .and_then(|ix| self.tabs.get(ix))
            .cloned();
        let pinned = &self.pinned;
        self.tabs.sort_by_key(|tab| !pinned.contains(tab));
        if let Some(current) = current {
            self.active = self
                .tabs
                .iter()
                .position(|tab| *tab == current)
                .map_or(0, |ix| ix + 1);
        }
    }

    fn normalize(&mut self) {
        self.active = self.active.min(self.tabs.len());
        let tabs = &self.tabs;
        self.closed.retain(|e| !tabs.contains(e));
        self.pinned.retain(|e| tabs.contains(e));
        self.pinned_first();
    }
}

/// 标题栏上显示着的是哪一页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Front {
    /// 服务器页
    Servers,
    /// 会话页
    Terms,
    /// 工作区页
    #[default]
    Workspaces,
    /// 任务页
    Tasks,
    /// 一个仓库（或子仓库）的 Git 页
    Repo(RepoEntry),
    /// 一个仓库（或子仓库）的文件页
    Files(RepoEntry),
    /// 远程页
    Ssh,
    /// 插件的一个页面（`插件/编号`）
    Plugin(String),
}

/// 读显示着的那一页：读不懂的（1.17 的终端标签页 `term`，2026-11-20 去掉了）当作工作区页，
/// 不让整个设置文件读不成。
fn lenient_front<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Front, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// 标题栏上开着的标签页：全局一份，和选了哪台服务器、哪个工作区都无关，像 VS Code 的编辑器标签：
/// 打开哪个就是哪个。只记在这台电脑上。
/// 1.16 以前是每个工作区各记一份（[`View`]），见 [`Settings::migrate_tabs`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tabs {
    /// 仓库和子仓库的标签页，按打开的先后；固定的排在最前。1.17 还有终端的标签页（`terms`），
    /// 后来去掉了，旧设置里的那一项读的时候不管
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<RepoEntry>,
    /// 显示着的那一页
    #[serde(default, deserialize_with = "lenient_front")]
    pub front: Front,
    /// 最近关掉的仓库标签页，新的在后；重新打开了就从这里去掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) closed: Vec<RepoEntry>,
    /// 固定的仓库标签页：排在最前面，没有关闭按钮，Ctrl+W 和中键也关不掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pinned: Vec<RepoEntry>,
}

/// 设置文件里还没有 [`Tabs`]（还没迁过来）时读到的那一份。
static NO_TABS: Tabs = Tabs {
    repos: Vec::new(),
    front: Front::Workspaces,
    closed: Vec::new(),
    pinned: Vec::new(),
};

impl Tabs {
    pub(crate) fn is_pinned(&self, entry: &RepoEntry) -> bool {
        self.pinned.contains(entry)
    }

    /// 固定的排到最前面，各自内部的先后不变。
    pub(crate) fn pinned_first(&mut self) {
        let pinned = &self.pinned;
        self.repos.sort_by_key(|tab| !pinned.contains(tab));
    }

    /// 理一遍：同一个只留一份；主机移除了的不留（`known` 说一台主机还在不在）；关掉的不含开着的；
    /// 显示着的那一页不在了就回到工作区页。
    fn normalize(&mut self, known: &dyn Fn(&str) -> bool) {
        let known = |entry: &RepoEntry| match entry.server.as_deref() {
            None => true,
            Some(id) => known(crate::machines::split_relay(id).map_or(id, |(via, _)| via)),
        };
        let mut seen = std::collections::HashSet::new();
        self.repos.retain(|e| known(e) && seen.insert(e.clone()));
        let repos = &self.repos;
        self.closed.retain(|e| known(e) && !repos.contains(e));
        let extra = self.closed.len().saturating_sub(TabGroup::MAX_CLOSED);
        self.closed.drain(..extra);
        self.pinned.retain(|e| repos.contains(e));
        self.pinned_first();
        let open = match &self.front {
            Front::Repo(entry) | Front::Files(entry) => self.repos.contains(entry),
            _ => true,
        };
        if !open {
            self.front = Front::Workspaces;
        }
    }
}

/// 一个工作区：它的仓库，和其中开着的那些标签页。1.14 起工作区保存在它所在的电脑上（见 `machines`），
/// 这里只剩旧设置读进来、交给本机的 kuaid 时用（[`Settings::store_migrated`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TabGroup {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) tabs: Vec<RepoEntry>,
    /// 选中的标签页：0 是仓库管理器，1 起是 `tabs` 里的
    #[serde(default)]
    pub(crate) active: usize,
    /// 最近关掉的标签页，新的在后；重新打开了就从这里去掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) closed: Vec<RepoEntry>,
    /// 这个工作区的仓库：在这里打开过的都算，关标签页不移出，要明确「从工作区移除」。
    /// 一个仓库可以在几个工作区里
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) repos: Vec<RepoEntry>,
    /// 固定的标签页：排在最前面，没有关闭按钮，Ctrl+W 和中键也关不掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pinned: Vec<RepoEntry>,
}

impl TabGroup {
    /// 最多记几个关掉的标签页
    pub(crate) const MAX_CLOSED: usize = 10;

    /// 固定的标签页排到最前面，各自内部的先后不变。选中的还是原来那个仓库。
    pub(crate) fn pinned_first(&mut self) {
        let current = self
            .active
            .checked_sub(1)
            .and_then(|ix| self.tabs.get(ix))
            .cloned();
        let pinned = &self.pinned;
        self.tabs.sort_by_key(|tab| !pinned.contains(tab));
        if let Some(current) = current {
            self.active = self
                .tabs
                .iter()
                .position(|tab| *tab == current)
                .map_or(0, |ix| ix + 1);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// 主机名单，界面读的那一份：名单本身由本机的 kuaid 保存（`fr_core::store::Store::servers`），
    /// 这里是它拼上这台电脑记的偏好（[`Self::host_prefs`]）。不存盘，只由
    /// `AppState::refresh_servers` 换（见 [`Self::set_servers`]）
    #[serde(skip)]
    servers: Vec<Server>,
    /// 插件自动列出的主机，一个来源（`插件/编号`）一份；只读，不在 [`Self::servers`] 里。没读到过是 None
    #[serde(skip)]
    found: Option<Vec<FoundServers>>,
    /// 名单读到了没有：读到之前不按它清理标签页这些（见 [`Self::normalize`]）
    #[serde(skip)]
    servers_loaded: bool,
    /// 这边刚移除、本机的 kuaid 还没确认的主机：它们名下记的映射、标签页这些先留着，确认了再清
    /// （没存成的话主机回来了，东西还在）。见 [`Self::set_servers`]
    #[serde(skip)]
    unconfirmed: std::collections::HashSet<String>,
    /// 2.1 以前存在设置里的主机名单：读进来交给本机的 kuaid（`machines::handover_ops`），交成了才
    /// 不再写回（见 [`Self::old_servers_handed`]）
    #[serde(default, rename = "servers", skip_serializing_if = "Vec::is_empty")]
    old_servers: Vec<Server>,
    /// 2.1 以前密码、口令存在这台电脑的钥匙圈里（Linux），还没交给本机 kuaid 的那几台主机的 id
    /// （见 `AppState::hand_over_secrets`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) old_secrets: Vec<String>,
    /// Linux：钥匙圈里远程页主机的密码、口令都已交给本机的 kuaid（见
    /// `AppState::hand_over_ssh_secrets`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) ssh_secrets_moved: bool,
    /// 这台电脑为各台主机记的：上次打开的目录、映射到本机的目录
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) host_prefs: Vec<HostPrefs>,
    /// 1.13 以前的仓库列表。1.14 起仓库列表保存在各台电脑上（见 `machines`）：本机的启动时交给本机
    /// 的 kuaid，服务器的第一次连上时并进那台服务器的列表。这一项原样留着不再改，退回旧版本还能用
    #[serde(default)]
    pub(crate) repos: Vec<RepoEntry>,
    /// 旧版本（1.0.x）存标签页的地方，读进来以后挪到第一个工作区里，不再写回去
    #[serde(default, skip_serializing)]
    open_tabs: Vec<RepoEntry>,
    #[serde(default, skip_serializing)]
    active_tab: usize,
    /// 1.13 以前的工作区，和 [`Self::repos`] 一样只在交给本机的 kuaid 时用，原样留着
    #[serde(default)]
    pub(crate) workspaces: Vec<TabGroup>,
    /// 1.13 以前现在用的是第几个工作区
    #[serde(default)]
    pub(crate) active_workspace: usize,
    /// 旧设置里的仓库列表和工作区已经交给本机的 kuaid 了（1.14 起）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) store_migrated: bool,
    /// 旧设置里各台服务器上的仓库（和起的名字）已经并进那台服务器的列表了：服务器的 id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) merged_servers: Vec<String>,
    /// 工作区页上选中的工作区（1.16 以前是「现在用的工作区」，标题栏的标签页跟着它换）
    #[serde(default)]
    pub(crate) current: WorkspaceKey,
    /// 1.16 以前各个工作区在这台电脑上记的标签页。现在只用来记工作区的名字、最近一次选它的时间；
    /// 开着的标签页在 [`Self::tabs`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) views: Vec<View>,
    /// 标题栏上开着的标签页（全局一份）。没有是还没从 [`Self::views`] 迁过来
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tabs: Option<Tabs>,
    /// 用过上面的工作区的服务器（工作区菜单里列出它们），按第一次用的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) used_machines: Vec<String>,
    #[serde(default)]
    pub language: Language,
    /// 界面上的时间按哪个时区（IANA 的名字）；空的是跟随系统
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub zone: String,
    /// 深色还是浅色：跟随系统，或者固定一种
    #[serde(default)]
    pub theme: ThemeChoice,
    /// 终端里的 AI 程序连着对话时，打开会话先显示终端还是对话；新建会话页打开时也照它
    /// （存的名字换过：默认改成对话，以前存下的「终端」多半只是那时的默认）
    #[serde(default, rename = "session_view")]
    pub session_show: SessionShow,
    /// 浅色时用哪套配色（`appearance::PALETTES` 里的 id）
    #[serde(default = "default_light_theme")]
    pub light_theme: String,
    /// 深色时用哪套配色
    #[serde(default = "default_dark_theme")]
    pub dark_theme: String,
    /// 第一次启动的欢迎页点了「暂时跳过」（见 `workspace.rs` 的 `welcome`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub welcome_skipped: bool,
    /// 打开仓库的对话框里也列以 `.` 开头的目录（「显示隐藏目录」）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) browse_hidden: bool,
    /// 退出前问一下（关主窗口就是退出）。会丢东西时不看它，总是问
    #[serde(default = "default_true")]
    pub confirm_quit: bool,
    /// 登录时自动启动，各台电脑一致。没设过是空的，各台照自己的启动项
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start_at_login: Option<bool>,
    /// 这台电脑的启动项照上面那项改到了哪（见 `look_sync.rs`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start_applied: Option<bool>,
    /// 每隔几分钟自动获取一次（只对正在看的那个仓库）；0 是不自动获取
    #[serde(default = "default_auto_fetch")]
    pub auto_fetch_minutes: u32,
    /// 改动并排着看（左边旧的、右边新的），不勾就是上下排在一栏里
    #[serde(default)]
    pub diff_split: bool,
    /// 文件清单按目录排成树（本地修改、提交详情、比较三处共用），不勾就是平铺
    #[serde(default)]
    pub file_tree: bool,
    /// 插件库排成卡片还是列表；键是 [`fr_front::store::LAYOUT_KEY`]
    #[serde(default)]
    pub plugin_layout: StoreLayout,
    /// 有两面的文件（插件能预览的文字）上次看的是不是预览：扩展名 → 是；没切过的照插件说的
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub preview_sides: BTreeMap<String, bool>,
    /// 文件页右边的大纲开着
    #[serde(default = "default_true")]
    pub outline: bool,
    /// 看改动时，插件能预览的文件上次看的是不是预览的对比：扩展名 → 是；没切过的，Markdown 看源文件，别的
    /// 看预览
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub diff_sides: BTreeMap<String, bool>,
    /// 比表格时只看改动的行
    #[serde(default)]
    pub diff_only: bool,
    /// 本地修改里不列未跟踪的文件
    #[serde(default)]
    pub hide_untracked: bool,
    /// 图片的改动怎么对比：0 并排，1 滑动，2 叠加
    #[serde(default)]
    pub image_diff: u8,
    /// 工作区有改动时切换分支、拉取：先贮藏，做完再恢复
    #[serde(default)]
    pub stash_before_switch: bool,
    /// 拉取时工作区有改动：不问，直接贮藏、拉完放回（拉取菜单里的开关）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pull_autostash: bool,
    /// 命令面板里最近用过的命令（id），新的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette_recent: Vec<String>,
    /// 手机的跳板机（「设置 → 手机」）：手机连不到内网主机时经它转发。没设是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_jump: Option<PhoneJump>,
    /// 手机连这台电脑用的 `地址:端口`（「设置 → 手机」）；空的是自动选择
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phone_address: String,
    /// 界面字体；空的是默认（见 `fonts::apply`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ui_font: String,
    /// 界面字号：正文多大（像素），别的字跟着按比例变
    #[serde(default = "default_ui_size")]
    pub ui_font_size: u8,
    /// 对话视图的字体；空的是跟随界面
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chat_font: String,
    /// 对话视图的字号（正文多大）；None 是跟随界面（见 `fonts::chat_size`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_font_size: Option<u8>,
    /// 代码的字号：改动、合并编辑器、文件页的编辑器（在改动上按住 Ctrl 滚滚轮也能调）
    #[serde(default = "default_code_size")]
    pub code_font_size: u8,
    /// 显示代码时一个 Tab 占几格
    #[serde(default = "default_tab_width")]
    pub tab_width: u8,
    /// 外部比较工具：`ext_tools::PRESETS` 里的名字、`custom`，空的是不用
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff_tool: String,
    /// 选「自定义命令」时的比较命令（`$LOCAL`、`$REMOTE` 换成文件）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff_tool_cmd: String,
    /// 外部合并工具，同上
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merge_tool: String,
    /// 选「自定义命令」时的合并命令（`$LOCAL`、`$REMOTE`、`$BASE`、`$MERGED`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merge_tool_cmd: String,
    /// 丢弃改动前先确认（确认框里勾「不再询问」就关了；丢弃以后都能撤销）
    #[serde(default = "default_true")]
    pub confirm_discard: bool,
    /// 本地修改默认用单列表（不勾是分栏：未暂存、已暂存分开列）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_single: bool,
    /// 各仓库自己切过的「分栏｜单列表」（和默认不一样的才记）：键是 `电脑|路径`，值为真是单列表
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub changes_views: std::collections::BTreeMap<String, bool>,
    /// 标签页上显示关闭按钮；关了以后用中键、Ctrl+W 或右键菜单关，免得手滑点到
    #[serde(default = "default_true")]
    pub(crate) tab_close_button: bool,
    /// 会话待查看时提醒：不在眼前的 AI 终端静默超时、对话会话等确认或做完一轮。通知默认全关；以前默认开着存下的
    /// 不算，所以换了名字
    #[serde(default, rename = "alert_sessions")]
    pub notify_terminal_stopped: bool,
    /// 上面那项开着、Kuai 又不在前台时，再发一条 Windows 通知（见 `toast`）
    #[serde(default, rename = "alert_system")]
    pub notify_terminal_system: bool,
    /// AI 终端静默多久算「待查看」，终端行带不带最后一行字
    #[serde(default, skip_serializing_if = "TermAlerts::is_default")]
    pub term_alerts: TermAlerts,
    /// 本机仓库的终端用哪个程序（`shell::local_shells` 里的 id）；空着自动挑
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub terminal_shell: String,
    /// 终端的字体、光标、滚动和复制（所有终端共用）
    #[serde(default, skip_serializing_if = "TerminalSettings::is_default")]
    pub terminal: TerminalSettings,
    /// 改过的快捷键：操作（`keymap.rs` 里的 id）→ 现在的键（GPUI 的写法，空的是去掉了）。没改过的
    /// 不存，用默认的
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keymap: std::collections::BTreeMap<String, Vec<String>>,
    /// 上面几项里各台电脑一致的（外观、终端、快捷键），上次和本机 kuaid 对过时是什么样（见 `look_sync.rs`）
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) look_seen: std::collections::BTreeMap<String, fr_core::ledger::Fields>,
    #[serde(default)]
    pub layout: Layout,
    // 1.16 以前仓库页「全部仓库」里卡片的收起、展开记在 collapsed_cards、expanded_cards 里；
    // 改成服务器页以后不要了，旧设置文件里的这两项读的时候忽略，下次保存就没了
    /// 工作区页里收起了子仓库的仓库（那一页默认展开）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) folded_subs: Vec<RepoEntry>,
    /// 服务器页里展开了子仓库的仓库（那一页默认收着：列的是整台的仓库，全展开太长）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfolded_subs: Vec<RepoEntry>,
    /// 各个仓库自己记的东西
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) repo_memos: Vec<RepoMemo>,
    /// 会话页（标题栏上的「会话」）里固定到顶上的终端和仓库、收起的仓库
    #[serde(default, skip_serializing_if = "TermHub::is_empty")]
    pub term_hub: TermHub,
    /// 上次关闭时窗口的位置和大小
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
    /// 窗口看的是哪台主机：空的是本机，别的是主机的 id（一个窗口只属于一台主机）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 主窗口以外再开的窗口（哪台主机、位置），下次启动时还原
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<SavedWindow>,
    /// 各台主机的窗口记着的：在哪一页、Git 和文件看的是哪个工作区的哪个仓库（按主机的键）
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub host_views: std::collections::BTreeMap<String, HostView>,
    /// 启动时和之后每隔一阵问一次 GitHub 有没有新版本（见 `update.rs`）
    #[serde(default = "default_true")]
    pub check_updates: bool,
    /// 更新到正式版，还是连预览版也要；没选过的是 None（见 [`Settings::update_channel`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<UpdateChannel>,
    /// 点过「跳过这一版」的版本号：标题栏上不再提示它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
}

/// 更新通道。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// 只更新到正式版
    #[default]
    Stable,
    /// 预览版（`2.25.0-preview.3`）也更新，正式版出来时照样更新过去
    Preview,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 2] = [UpdateChannel::Stable, UpdateChannel::Preview];

    /// 没选过的，装着 `version` 时记成哪个：装的是预览版就接着收预览版。
    fn of(version: &str) -> Option<UpdateChannel> {
        version.contains('-').then_some(UpdateChannel::Preview)
    }

    /// 设置页下拉框里的键
    pub fn key(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Preview => "preview",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UpdateChannel::Stable => tr("正式版"),
            UpdateChannel::Preview => tr("预览版"),
        }
    }
}

/// 主窗口以外再开的一个窗口。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    /// 看的是哪台主机（空的是本机）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
}

/// Git、文件上面那一行选的是哪一组仓库。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WsPick {
    /// 还没选过：有工作区就是第一个，没有就是「未加入工作区」
    #[default]
    Auto,
    /// 这台主机上的一个工作区（工作区的 id）
    Workspace(String),
    /// 这台主机上没加入任何工作区的仓库
    Unbound,
    /// 这台主机上的全部仓库（不按工作区筛）
    All,
}

impl WsPick {
    fn is_auto(&self) -> bool {
        *self == WsPick::Auto
    }
}

/// 一台主机的窗口在这台电脑上记的东西。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostView {
    /// Git、文件上面那一行选的工作区
    #[serde(default)]
    pub group: WsPick,
    /// Git、文件看的仓库
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoEntry>,
    /// 各个工作区上次看的仓库（换回那个工作区时回到它）；键是工作区的 id，「未加入工作区」是空串
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub last: std::collections::BTreeMap<String, RepoEntry>,
    /// 选仓库的框里筛的工作区；空的是全部，`-` 是未加入工作区
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pick: String,
    /// Git、文件上面那一行标签：各组固定的、拖动排过的先后，键同 `last`
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tabs: std::collections::BTreeMap<String, TabOrder>,
    /// 新建会话页上次选的
    #[serde(default, skip_serializing_if = "SessionForm::is_empty")]
    pub form: SessionForm,
}

/// 一组仓库在标签行上的先后（见 `HostView::tabs`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabOrder {
    /// 固定的，按固定的先后排在最前；子仓库固定了才有标签
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<RepoEntry>,
    /// 没固定的拖动排过的先后；没排过的跟在后面，照这一组里的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<RepoEntry>,
}

impl TabOrder {
    pub fn is_empty(&self) -> bool {
        self.pinned.is_empty() && self.order.is_empty()
    }

    /// 仓库换了一种写法（`from` → `to`，同一台电脑认出来了）：固定的、排过的跟着换，它的子仓库
    /// 也换；已经有新写法的去掉旧的。返回改了没有。
    pub fn remap(&mut self, from: &RepoEntry, to: &RepoEntry) -> bool {
        let moved = |entry: &RepoEntry| -> Option<RepoEntry> {
            if entry == from {
                return Some(to.clone());
            }
            from.contains(entry).then(|| RepoEntry {
                server: to.server.clone(),
                path: format!(
                    "{}{}",
                    to.path.trim_end_matches(['/', '\\']),
                    &entry.path[from.path.trim_end_matches(['/', '\\']).len()..]
                ),
            })
        };
        let mut changed = false;
        for list in [&mut self.pinned, &mut self.order] {
            let mut out: Vec<RepoEntry> = Vec::with_capacity(list.len());
            for entry in list.drain(..) {
                let entry = match moved(&entry) {
                    Some(new) => {
                        changed = true;
                        new
                    }
                    None => entry,
                };
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
            *list = out;
        }
        changed
    }
}

/// 新建会话页上次选的（各台主机各记各的）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionForm {
    /// 仓库的路径；空串是「不选仓库」，None 是没选过
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// 预设的 id；空串是只开终端，None 是没选过（用设置里「默认运行」的）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// 各个预设上次选的（模型, 思考深度）；都是默认的不记
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub models: std::collections::BTreeMap<String, (String, String)>,
    /// 上次选的仓库或目录（连同所在主机）；`repo` 是旧版只记路径的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_entry: Option<RepoEntry>,
    /// 最近用过的仓库的路径，新的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<String>,
    /// 最近用过的仓库（连同所在主机），新的在前；`recent` 是旧版只记路径的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_repos: Vec<RepoEntry>,
    /// 开过会话的、不是仓库的目录（「其他目录…」选的）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
    /// 仓库照哪个工作区列；没选过的是全部
    #[serde(default, skip_serializing_if = "WsPick::is_auto")]
    pub space: WsPick,
    /// 对话会话：各个预设上次选的（模型, 思考深度），程序报的编号；都是默认的不记
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub chat_models: std::collections::BTreeMap<String, (String, String)>,
    /// 对话会话：各个预设上次选的速度档；没选过的不记
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub chat_tiers: std::collections::BTreeMap<String, String>,
    /// 对话会话：各个预设上次选的权限模式；没选过的不记
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub chat_modes: std::collections::BTreeMap<String, String>,
    /// 各种运行环境里上次填的
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub boxes: crate::runner::Boxes,
}

impl SessionForm {
    fn is_empty(&self) -> bool {
        *self == SessionForm::default()
    }
}

/// 一个仓库的第几个终端（会话页里固定的终端按它认：终端重启以后编号换了，位置还是这个）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TermSlot {
    #[serde(flatten)]
    pub entry: RepoEntry,
    pub number: u32,
}

/// 会话页（标题栏上的「会话」）在这台电脑上记的东西，不同步到别的电脑。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermHub {
    /// 固定的终端，按固定的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_terms: Vec<TermSlot>,
    /// 拖动排过的没固定的终端：同一个仓库的按这里的先后排，没排过的（新开的）跟在后面、按编号排。
    /// 各个仓库的混在一起记，只看同一个仓库的前后；终端结束了就去掉
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<TermSlot>,
    /// 固定的仓库，按固定的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_repos: Vec<RepoEntry>,
    /// 收起的仓库：下面不列它的终端
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed_repos: Vec<RepoEntry>,
    /// 会话页左栏收起了「临时会话」的主机（本机是空串）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed_temp: Vec<String>,
    /// 详情面板里收起的几段：插件面板（`插件/编号`）、`files`；平时收着的、点开了的：`+providers`、
    /// `+sessions`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shut_panels: Vec<String>,
}

impl TermHub {
    fn is_empty(&self) -> bool {
        self.pinned_terms.is_empty()
            && self.order.is_empty()
            && self.pinned_repos.is_empty()
            && self.collapsed_repos.is_empty()
            && self.collapsed_temp.is_empty()
            && self.shut_panels.is_empty()
    }
}

/// 会话页的提醒（`term_board.rs`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TermAlerts {
    /// AI 程序静默超过几分钟、之后又没看过，算「待查看」（进标题栏的角标、提醒）：分开设的几家
    /// （[`TermAlerts::programs`]）按 id 存
    #[serde(flatten)]
    pub waits: BTreeMap<String, u32>,
    /// 别的 AI 程序
    pub other: u32,
    /// 会话页、仓库终端页的终端行下面多一行屏幕上的最后一行字
    pub last_line: bool,
}

impl Default for TermAlerts {
    fn default() -> Self {
        TermAlerts {
            waits: (TermAlerts::programs())
                .filter_map(|program| Some((program.id.to_string(), program.wait?)))
                .collect(),
            other: fr_core::program::OTHER_WAIT,
            last_line: false,
        }
    }
}

impl TermAlerts {
    /// 静默超时分开设的几家：程序表里设了 `wait` 的。
    pub fn programs() -> impl Iterator<Item = Program> {
        Program::all().filter(|program| program.wait.is_some())
    }

    /// 程序 `id` 静默几分钟算「待查看」；None 是别的 AI 程序。
    pub fn minutes(&self, id: Option<&str>) -> u32 {
        let program = id.and_then(Program::by_id).filter(|p| p.wait.is_some());
        match program {
            Some(program) => {
                (self.waits.get(program.id).copied()).unwrap_or_else(|| program.wait_minutes())
            }
            None => self.other,
        }
    }

    pub fn set_minutes(&mut self, id: Option<&str>, minutes: u32) {
        match id {
            Some(id) => {
                self.waits.insert(id.to_string(), minutes);
            }
            None => self.other = minutes,
        }
    }

    /// 程序 `program` 静默多久算「待查看」。
    pub fn wait(&self, program: Program) -> std::time::Duration {
        let id = program.wait.map(|_| program.id);
        fr_core::session_state::wait_after(self.minutes(id))
    }

    /// 设置里能选的分钟数
    pub const MINUTES: [u32; 8] = [1, 2, 3, 5, 10, 15, 30, 60];

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 手改设置文件写了 0 这类：至少 1 分钟。不分开设的程序去掉。
    pub(crate) fn normalize(&mut self) {
        (self.waits).retain(|id, _| Program::by_id(id).is_some_and(|p| p.wait.is_some()));
        for minutes in self.waits.values_mut().chain([&mut self.other]) {
            *minutes = (*minutes).clamp(1, 24 * 60);
        }
    }
}

/// 终端的外观和操作习惯：所有终端共用，改了马上生效。默认值就是 1.9 以前写死的那一套，
/// 升上来以后看不出变化。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// 等宽字体
    pub font: String,
    /// 中文这些 `font` 里没有的字用哪个字体；空着由系统挑。字宽由格子定，换它不影响对齐
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cjk_font: String,
    /// 字号（[`TerminalSettings::MIN_SIZE`]～[`TerminalSettings::MAX_SIZE`] 的整数）
    pub font_size: f32,
    /// 行高是字号的几倍（[`TerminalSettings::LINE_HEIGHTS`] 里的一档）
    pub line_height: f32,
    /// 光标的样子；终端里的程序可以临时改成别的
    pub cursor: TerminalCursor,
    pub cursor_blink: bool,
    /// 每个终端留多少行往回翻（[`TerminalSettings::SCROLLBACKS`] 里的一档）
    pub scrollback: usize,
    /// 用鼠标选中文字就复制到剪贴板
    pub copy_on_select: bool,
    pub right_click: RightClick,
    /// Ctrl+V 交给终端里的程序（vim 的列选择这类要用到它），粘贴改用 Ctrl+Shift+V、Shift+Insert
    pub ctrl_v_to_program: bool,
    /// 终端获得焦点时把中文输入法切到英文模式（只 Windows）。默认关：在终端里用中文和 AI 对话的
    /// 人多，每次点进终端都被切成英文反而碍事
    pub ime_english: bool,
}

/// 光标的样子。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalCursor {
    #[default]
    Block,
    Beam,
    Underline,
}

impl TerminalCursor {
    pub const ALL: [TerminalCursor; 3] = [
        TerminalCursor::Block,
        TerminalCursor::Beam,
        TerminalCursor::Underline,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TerminalCursor::Block => tr("方块"),
            TerminalCursor::Beam => tr("竖线"),
            TerminalCursor::Underline => tr("下划线"),
        }
    }
}

/// 在终端里点右键做什么。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RightClick {
    /// 选着字就复制，没选就粘贴（和 Windows 终端一样）
    #[default]
    Paste,
    /// 弹出菜单
    Menu,
}

impl RightClick {
    pub const ALL: [RightClick; 2] = [RightClick::Paste, RightClick::Menu];

    pub fn label(self) -> &'static str {
        match self {
            RightClick::Paste => tr("有选中时复制，否则粘贴"),
            RightClick::Menu => tr("显示菜单"),
        }
    }
}

impl TerminalSettings {
    /// Linux 上这台电脑没装时，画的时候换成系统的等宽字体（`fonts::usable`）
    pub(crate) const DEFAULT_FONT: &str = if cfg!(windows) {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    };
    pub const DEFAULT_SIZE: f32 = 13.;
    pub const MIN_SIZE: f32 = 9.;
    pub const MAX_SIZE: f32 = 24.;
    pub const LINE_HEIGHTS: [f32; 5] = [1., 1.1, 1.25, 1.4, 1.6];
    pub const SCROLLBACKS: [usize; 5] = [1_000, 5_000, 10_000, 50_000, 100_000];

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 手改设置文件写了别的数：收到范围里、最近的一档。
    pub(crate) fn normalize(&mut self) {
        if self.font.trim().is_empty() {
            self.font = Self::DEFAULT_FONT.to_string();
        }
        self.font_size = if self.font_size.is_finite() {
            self.font_size.round().clamp(Self::MIN_SIZE, Self::MAX_SIZE)
        } else {
            Self::DEFAULT_SIZE
        };
        let wanted = self.line_height;
        self.line_height = Self::LINE_HEIGHTS
            .into_iter()
            .min_by(|a, b| (a - wanted).abs().total_cmp(&(b - wanted).abs()))
            .unwrap_or(1.25);
        if !self.line_height.is_finite() || !wanted.is_finite() {
            self.line_height = 1.25;
        }
        self.scrollback = Self::SCROLLBACKS
            .into_iter()
            .min_by_key(|choice| choice.abs_diff(self.scrollback))
            .unwrap_or(10_000);
    }

    /// 一格有多高（像素）：字号乘行高，取整，画出来的线上下才接得上。
    pub fn cell_height(&self) -> f32 {
        (self.font_size * self.line_height).round()
    }
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font: Self::DEFAULT_FONT.to_string(),
            cjk_font: String::new(),
            font_size: Self::DEFAULT_SIZE,
            line_height: 1.25,
            cursor: TerminalCursor::Block,
            cursor_blink: false,
            scrollback: 10_000,
            copy_on_select: false,
            right_click: RightClick::Paste,
            ctrl_v_to_program: false,
            ime_english: false,
        }
    }
}

/// AI 会话的两种展示：终端里程序自己的界面，或者照它存的记录画的对话。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionShow {
    #[default]
    Chat,
    Terminal,
}

impl SessionShow {
    pub const ALL: [SessionShow; 2] = [SessionShow::Chat, SessionShow::Terminal];

    pub fn key(self) -> &'static str {
        match self {
            SessionShow::Terminal => "terminal",
            SessionShow::Chat => "chat",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionShow::Terminal => tr("终端"),
            SessionShow::Chat => tr("对话"),
        }
    }
}

/// 用哪套主题。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// 跟着 Windows 的深色、浅色设置走
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => tr("跟随系统"),
            ThemeChoice::Light => tr("浅色"),
            ThemeChoice::Dark => tr("深色"),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        let mut settings = Self {
            servers: Vec::new(),
            found: None,
            servers_loaded: false,
            unconfirmed: Default::default(),
            old_servers: Vec::new(),
            old_secrets: Vec::new(),
            ssh_secrets_moved: false,
            host_prefs: Vec::new(),
            repos: Vec::new(),
            open_tabs: Vec::new(),
            active_tab: 0,
            workspaces: Vec::new(),
            active_workspace: 0,
            store_migrated: false,
            merged_servers: Vec::new(),
            current: WorkspaceKey::default(),
            views: Vec::new(),
            tabs: None,
            used_machines: Vec::new(),
            language: Language::default(),
            zone: String::new(),
            // 新装的默认深色。设置文件里没有这一项（1.1 以前的）
            // 时取 ThemeChoice 的默认值，照旧跟随系统，见 parse 的测试
            theme: ThemeChoice::Dark,
            session_show: SessionShow::default(),
            light_theme: default_light_theme(),
            dark_theme: default_dark_theme(),
            browse_hidden: false,
            welcome_skipped: false,
            confirm_quit: true,
            start_at_login: None,
            start_applied: None,
            auto_fetch_minutes: default_auto_fetch(),
            diff_split: false,
            file_tree: false,
            plugin_layout: StoreLayout::default(),
            preview_sides: BTreeMap::new(),
            outline: true,
            diff_sides: BTreeMap::new(),
            diff_only: false,
            image_diff: 0,
            hide_untracked: false,
            stash_before_switch: false,
            pull_autostash: false,
            palette_recent: Vec::new(),
            phone_jump: None,
            phone_address: String::new(),
            ui_font: String::new(),
            ui_font_size: UI_SIZE,
            chat_font: String::new(),
            chat_font_size: None,
            code_font_size: default_code_size(),
            tab_width: default_tab_width(),
            diff_tool: String::new(),
            diff_tool_cmd: String::new(),
            merge_tool: String::new(),
            merge_tool_cmd: String::new(),
            confirm_discard: true,
            changes_single: false,
            changes_views: Default::default(),
            tab_close_button: true,
            notify_terminal_stopped: false,
            notify_terminal_system: false,
            term_alerts: TermAlerts::default(),
            terminal_shell: String::new(),
            terminal: TerminalSettings::default(),
            keymap: std::collections::BTreeMap::new(),
            look_seen: Default::default(),
            layout: Layout::default(),
            folded_subs: Vec::new(),
            unfolded_subs: Vec::new(),
            repo_memos: Vec::new(),
            term_hub: TermHub::default(),
            host: String::new(),
            windows: Vec::new(),
            host_views: std::collections::BTreeMap::new(),
            window: None,
            check_updates: true,
            update_channel: None,
            skipped_version: None,
        };
        settings.normalize();
        settings
    }
}

impl Settings {
    /// 更新通道，没选过的是正式版。
    pub fn update_channel(&self) -> UpdateChannel {
        self.update_channel.unwrap_or_default()
    }

    /// 读进来以后理一遍：旧版本的标签页挪进第一个工作区；保证至少有一个工作区、下标不越界。
    /// 补上的那个工作区不起名字：这时界面语言还没定（语言也在设置里），交给本机的 kuaid 时
    /// 再叫「默认」（[`crate::machines::migration_ops`]）。原来在这里起，英文界面也叫「默认」。
    pub(crate) fn normalize(&mut self) {
        // 记下来：以后更新到正式版了，也还收预览版
        self.update_channel =
            (self.update_channel).or(UpdateChannel::of(env!("CARGO_PKG_VERSION")));
        if self.workspaces.is_empty() {
            self.workspaces.push(TabGroup {
                name: String::new(),
                tabs: std::mem::take(&mut self.open_tabs),
                active: self.active_tab,
                ..TabGroup::default()
            });
        }
        self.open_tabs.clear();
        self.active_tab = 0;
        self.active_workspace = self.active_workspace.min(self.workspaces.len() - 1);
        let repos = &self.repos;
        for group in &mut self.workspaces {
            group.active = group.active.min(group.tabs.len());
            // 关掉的标签页：又开着的、仓库已经不在列表里的都不用记
            let tabs = &group.tabs;
            group
                .closed
                .retain(|e| repos.contains(e) && !tabs.contains(e));
            // 工作区的仓库：开着的、刚关掉的都算（1.4 以前的设置里没有这一项，就是这样补出来的）；
            // 已经不在仓库列表里、也没开着的去掉
            for entry in group.tabs.iter().chain(&group.closed) {
                if !group.repos.contains(entry) {
                    group.repos.push(entry.clone());
                }
            }
            let tabs = &group.tabs;
            group
                .repos
                .retain(|e| repos.contains(e) || tabs.contains(e));
            // 固定的只能是开着的
            group.pinned.retain(|e| tabs.contains(e));
            group.pinned_first();
        }
        // 手改设置文件写了别的数：收到最近的一档
        if !AUTO_FETCH_CHOICES.contains(&self.auto_fetch_minutes) {
            self.auto_fetch_minutes = AUTO_FETCH_CHOICES
                .into_iter()
                .min_by_key(|choice| choice.abs_diff(self.auto_fetch_minutes))
                .unwrap_or(0);
        }
        // 手改设置文件写了范围外的字号：收到范围里
        self.ui_font_size = self.ui_font_size.clamp(*UI_SIZES.start(), *UI_SIZES.end());
        self.chat_font_size = self
            .chat_font_size
            .map(|size| size.clamp(*CHAT_SIZES.start(), *CHAT_SIZES.end()));
        self.terminal.normalize();
        self.term_alerts.normalize();
        // 2.1 以前「上次打开的目录」、映射记在主机名单里：挪进这台电脑的偏好
        for server in &mut self.old_servers {
            let prefs = HostPrefs {
                id: server.id.clone(),
                last_dir: server.last_dir.take(),
                mappings: std::mem::take(&mut server.mappings),
            };
            if !prefs.is_empty() && !self.host_prefs.iter().any(|kept| kept.id == prefs.id) {
                self.host_prefs.push(prefs);
            }
        }
        // 主机移除了，记的它上面的东西就不留。经主机连的那几台（`A>B`）跟着那台主机。名单还没
        // 读到（刚读完设置文件，名单在本机的 kuaid 那里）时都留着，读到以后再理一遍；旧名单里还没
        // 交出去的也算在；这边刚移除、还没确认的也先留着
        let (servers, old, loaded) = (&self.servers, &self.old_servers, self.servers_loaded);
        let unconfirmed = &self.unconfirmed;
        let listed = |id: &str| {
            !loaded
                || servers.iter().chain(old).any(|server| server.id == id)
                || unconfirmed.contains(id)
                // 自动列出的：来源可能只是一时没列出它
                || auto_listed(id)
        };
        let known =
            |key: &str| listed(crate::machines::split_relay(key).map_or(key, |(via, _)| via));
        let known_machine = |machine: &str| machine == crate::machines::LOCAL || listed(machine);
        // 这台电脑为主机记的偏好：空的不留，主机移除了的也不留
        let mut seen = std::collections::HashSet::new();
        self.host_prefs
            .retain(|prefs| !prefs.is_empty() && known(&prefs.id) && seen.insert(prefs.id.clone()));
        // 仓库记的东西：空的不留，服务器移除了它上面的仓库的也不留。仓库从列表里移除时另外清掉
        self.repo_memos
            .retain(|memo| !memo.is_empty() && memo.repo.server.as_deref().is_none_or(known));
        let mut seen = std::collections::HashSet::new();
        self.folded_subs
            .retain(|e| e.server.as_deref().is_none_or(known) && seen.insert(e.clone()));
        let mut seen = std::collections::HashSet::new();
        self.unfolded_subs
            .retain(|e| e.server.as_deref().is_none_or(known) && seen.insert(e.clone()));
        // 各个工作区在这台电脑上记的标签页：同一个只留一份，服务器移除了它上面的不留
        let mut seen = std::collections::HashSet::new();
        self.views
            .retain(|view| known_machine(&view.key.machine) && seen.insert(view.key.clone()));
        for view in &mut self.views {
            view.normalize();
        }
        let mut seen = std::collections::HashSet::new();
        self.used_machines.retain(|id| {
            known_machine(id) && *id != crate::machines::LOCAL && seen.insert(id.clone())
        });
        self.merged_servers.retain(|id| known_machine(id));
        if !known_machine(&self.current.machine) {
            self.current = WorkspaceKey::default();
        }
        self.migrate_tabs();
        let (servers, old, loaded) = (&self.servers, &self.old_servers, self.servers_loaded);
        let unconfirmed = &self.unconfirmed;
        if let Some(tabs) = &mut self.tabs {
            tabs.normalize(&|machine| {
                machine == crate::machines::LOCAL
                    || !loaded
                    || servers.iter().chain(old).any(|server| server.id == machine)
                    || unconfirmed.contains(machine)
                    || auto_listed(machine)
            });
        }
    }

    /// 主机名单里用户自己加的（见 `servers` 字段）。插件自动列出的也要的用 [`Self::every_server`]。
    pub fn servers(&self) -> &[Server] {
        &self.servers
    }

    /// 自己加的，后面是插件自动列出的。
    pub fn every_server(&self) -> impl Iterator<Item = &Server> {
        let found = self.found.iter().flatten().flat_map(|one| &one.servers);
        self.servers.iter().chain(found)
    }

    /// 名单里没有 `id` 是真的没有了；自动列出的，它的来源还没列过（读到名单以前也算）时说不准。
    pub(crate) fn surely_gone(&self, id: &str) -> bool {
        if self.server(id).is_some() {
            return false;
        }
        let maybe = |found: &FoundServers| found.pending && found.lists(id);
        !auto_listed(id) || (self.found.as_ref()).is_some_and(|all| !all.iter().any(maybe))
    }

    /// 换上本机 kuaid 推来的自动列出的主机。还没列过的来源（kuaid 刚重启）留着上次的。变了回 true。
    pub(crate) fn set_found(&mut self, found: &[fr_core::store::Found]) -> bool {
        let last = |id: &str| (self.found.iter().flatten()).find(|one| one.id == id);
        let next: Vec<FoundServers> = (found.iter())
            .map(|one| FoundServers {
                id: one.id.clone(),
                pending: one.pending,
                servers: match one.pending && one.servers.is_empty() {
                    true => last(&one.id).map_or_else(Vec::new, |last| last.servers.clone()),
                    false => (one.servers.iter())
                        .map(|server| Server::of(server, self.host_pref(&server.id)))
                        .collect(),
                },
            })
            .collect();
        let changed = self.found.as_ref() != Some(&next);
        self.found = Some(next);
        changed
    }

    /// 主机 `from` 和 `to`（都是编号）认出是同一台、并成了一条：记在 `from` 名下的（上次看的、标签页、映射……）都改到 `to`
    /// 名下。写在哪些地方不一一列举：存的样子里整个换一遍，编号是随机的，别的字不会和它一样。
    pub(crate) fn rename_server(&mut self, from: &str, to: &str) {
        fn walk(value: &mut serde_json::Value, rename: &dyn Fn(&str) -> Option<String>) {
            use serde_json::Value;
            match value {
                Value::String(text) => {
                    if let Some(now) = rename(text) {
                        *text = now;
                    }
                }
                Value::Array(list) => list.iter_mut().for_each(|one| walk(one, rename)),
                Value::Object(map) => {
                    for (key, mut value) in std::mem::take(map) {
                        walk(&mut value, rename);
                        let key = rename(&key).unwrap_or(key);
                        // 留下的那条自己记过的不盖掉
                        map.entry(key).or_insert(value);
                    }
                }
                _ => {}
            }
        }
        let relayed = format!("{from}>");
        let rename = |text: &str| match text.strip_prefix(&relayed) {
            Some(rest) => Some(format!("{to}>{rest}")),
            None => (text == from).then(|| to.to_string()),
        };
        let Ok(mut value) = serde_json::to_value(&*self) else {
            return;
        };
        walk(&mut value, &rename);
        let Ok(mut next) = serde_json::from_value::<Settings>(value) else {
            return;
        };
        // 不存盘的几项照旧
        next.layout.narrow_open = self.layout.narrow_open;
        next.servers = std::mem::take(&mut self.servers);
        next.found = self.found.take();
        next.servers_loaded = self.servers_loaded;
        next.unconfirmed = std::mem::take(&mut self.unconfirmed);
        *self = next;
    }

    /// 换上新读到的名单：`servers` 是本机 kuaid 存着的那几项，各台拼上这台电脑记的偏好。换完按它把
    /// 已移除的主机名下记的东西清掉。`confirmed`：名单是存下了的（kuaid 推来、从文件读的）；不是的
    /// （这边刚改、还没存成）移除了的主机名下记的先留着，等确认了再清。返回名单变没变（头一次读到
    /// 也算变了）。只给 `AppState::refresh_servers` 用。
    pub(crate) fn set_servers(
        &mut self,
        servers: &[fr_core::store::Server],
        confirmed: bool,
    ) -> bool {
        let next: Vec<Server> = servers
            .iter()
            .map(|server| Server::of(server, self.host_pref(&server.id)))
            .collect();
        let was_unconfirmed = !self.unconfirmed.is_empty();
        match confirmed {
            true => self.unconfirmed.clear(),
            false => self.unconfirmed.extend(
                (self.servers.iter())
                    .filter(|old| !next.iter().any(|server| server.id == old.id))
                    .map(|old| old.id.clone()),
            ),
        }
        if self.servers_loaded && self.servers == next {
            // 名单没变，先前留着的确认了：按名单清（算变了，好存盘）
            if was_unconfirmed && confirmed {
                self.normalize();
                return true;
            }
            return false;
        }
        self.servers = next;
        self.servers_loaded = true;
        self.normalize();
        true
    }

    /// 2.1 以前存在设置里的主机名单，还没交给本机 kuaid 的。
    pub(crate) fn old_servers(&self) -> &[Server] {
        &self.old_servers
    }

    /// 旧名单交给本机的 kuaid 了：设置里不再留。
    pub(crate) fn old_servers_handed(&mut self) {
        self.old_servers.clear();
    }

    /// 这台电脑为主机 `id` 记的偏好；没记过是 None。
    pub(crate) fn host_pref(&self, id: &str) -> Option<&HostPrefs> {
        self.host_prefs.iter().find(|prefs| prefs.id == id)
    }

    /// 改这台电脑为主机 `id` 记的偏好（没记过就新建），界面读的名单跟着换。改完是空的不留。
    pub(crate) fn edit_host_pref(&mut self, id: &str, edit: impl FnOnce(&mut HostPrefs)) {
        let at = match self.host_prefs.iter().position(|prefs| prefs.id == id) {
            Some(at) => at,
            None => {
                self.host_prefs.push(HostPrefs {
                    id: id.to_string(),
                    ..HostPrefs::default()
                });
                self.host_prefs.len() - 1
            }
        };
        edit(&mut self.host_prefs[at]);
        let prefs = self.host_prefs[at].clone();
        let found = self.found.iter_mut().flatten();
        let mut every = (self.servers.iter_mut()).chain(found.flat_map(|one| &mut one.servers));
        if let Some(server) = every.find(|server| server.id == id) {
            server.last_dir = prefs.last_dir.clone();
            server.mappings = prefs.mappings.clone();
        }
        if prefs.is_empty() {
            self.host_prefs.remove(at);
        }
    }

    /// 1.16 以前开着的标签页是每个工作区各记一份（[`View`]）。改成全局一份时只带上现在用的工作区
    /// 那一份，别的工作区的不自动开出来，免得一升级标题栏就堆满。
    /// 迁过了（[`Self::tabs`] 有了）就不再动。
    pub(crate) fn migrate_tabs(&mut self) {
        if self.tabs.is_some() {
            return;
        }
        let mut tabs = Tabs::default();
        if let Some(view) = self.view(&self.current).cloned() {
            // 0 是原来的「仓库」页，现在是服务器页
            tabs.front = match view.active.checked_sub(1).and_then(|ix| view.tabs.get(ix)) {
                Some(entry) => Front::Repo(entry.clone()),
                None if view.active == 0 && !view.tabs.is_empty() => Front::Servers,
                None => Front::Workspaces,
            };
            tabs.repos = view.tabs;
            tabs.closed = view.closed;
            tabs.pinned = view.pinned;
        }
        self.tabs = Some(tabs);
    }

    /// 标题栏上开着的标签页。
    pub(crate) fn tabs(&self) -> &Tabs {
        self.tabs.as_ref().unwrap_or(&NO_TABS)
    }

    pub(crate) fn tabs_mut(&mut self) -> &mut Tabs {
        self.tabs.get_or_insert_with(Tabs::default)
    }

    /// 这个工作区在这台电脑上记的标签页；没记过就是空的。
    pub(crate) fn view(&self, key: &WorkspaceKey) -> Option<&View> {
        self.views.iter().find(|view| view.key == *key)
    }

    /// 同 [`Self::view`]，没记过就新建一份。
    pub(crate) fn view_mut(&mut self, key: &WorkspaceKey) -> &mut View {
        let at = match self.views.iter().position(|view| view.key == *key) {
            Some(at) => at,
            None => {
                self.views.push(View::new(key.clone()));
                self.views.len() - 1
            }
        };
        &mut self.views[at]
    }

    /// 主机 `id`；自动列出的也算。
    pub fn server(&self, id: &str) -> Option<&Server> {
        self.every_server().find(|server| server.id == id)
    }

    /// 盘符映射的共享名（网络路径 `\\kuai\<共享名>`，资源管理器里也显示它）：服务器名加目录名。
    /// 网络路径里只能有英文字母、数字（见 [`fr_mount::unc_share`]），中文的服务器名都变成横线，
    /// 更容易和别的映射重；在网络路径里重了，就再加上这条是所有映射里的第几条。
    pub(crate) fn share_name(&self, server: &Server, mapping: &Mapping) -> String {
        let name = |server: &Server, mapping: &Mapping| match base_name(&mapping.remote) {
            "" => server.name.clone(),
            dir => format!("{}-{dir}", server.name),
        };
        let mine = name(server, mapping);
        let unc = fr_mount::unc_share(&mine);
        let all = || {
            self.every_server()
                .flat_map(|s| s.mappings.iter().map(move |m| (s, m)))
        };
        let clash =
            all().any(|(s, m)| m.id != mapping.id && fr_mount::unc_share(&name(s, m)) == unc);
        match (clash, all().position(|(_, m)| m.id == mapping.id)) {
            (true, Some(at)) => format!("{mine}-{}", at + 1),
            _ => mine,
        }
    }

    /// 资源管理器里这个盘的共享名（网络路径里实际的那个），和要写进 `_LabelFromReg` 的名称：
    /// 起了名称用名称；没起、共享名里有网络路径放不下的字（中文服务器名等）时用原来的共享名，
    /// 不然显示成一串横线。映射成文件夹的没有名称。
    pub(crate) fn explorer_name(
        &self,
        server: &Server,
        mapping: &Mapping,
    ) -> (String, Option<String>) {
        let share = self.share_name(server, mapping);
        let unc = fr_mount::unc_share(&share);
        let label = match mapping.drive_name() {
            Some(name) => Some(name.to_string()),
            None if mapping.is_drive() && unc != share => Some(share),
            None => None,
        };
        (unc, label)
    }

    /// 连接这台服务器要依次经过的跳板机：第一台从本机直接连，最后一台连到这台服务器。
    /// 不经跳板机的是空的。
    pub fn route(&self, id: &str) -> Vec<&Server> {
        route(&self.servers, id)
    }

    /// `id` 这台服务器能不能把 `jump` 当跳板机：得是另一台已配置的服务器、用 SSH 连，而且它不经 `id` 连接
    /// （不然绕圈）。`id` 是还没加进来的新服务器时传空串。
    pub fn can_jump(&self, id: &str, jump: &str) -> bool {
        jump != id
            && (self.server(jump)).is_some_and(|server| server.reach.is_none())
            && !self.route(jump).iter().any(|server| server.id == id)
    }

    /// 经这台服务器连接的服务器（直接把它选作跳板机的）。
    pub fn jump_users(&self, id: &str) -> Vec<&Server> {
        self.servers
            .iter()
            .filter(|server| server.jump.as_deref() == Some(id))
            .collect()
    }

    /// 这个仓库记的东西。
    pub fn memo(&self, repo: &RepoEntry) -> Option<&RepoMemo> {
        self.repo_memos.iter().find(|memo| memo.repo == *repo)
    }

    /// 改这个仓库记的东西；原来没有就新建一份，改完是空的就不留。
    pub(crate) fn edit_memo(&mut self, repo: &RepoEntry, edit: impl FnOnce(&mut RepoMemo)) {
        let ix = match self.repo_memos.iter().position(|memo| memo.repo == *repo) {
            Some(ix) => ix,
            None => {
                self.repo_memos.push(RepoMemo {
                    repo: repo.clone(),
                    name: None,
                    hidden_refs: Vec::new(),
                    recent_messages: Vec::new(),
                    deleted_branches: Vec::new(),
                    pinned_branches: Vec::new(),
                    pinned_dirs: Vec::new(),
                    graph_stashes: false,
                    first_parent: false,
                    forge_remote: String::new(),
                });
                self.repo_memos.len() - 1
            }
        };
        edit(&mut self.repo_memos[ix]);
        if self.repo_memos[ix].is_empty() {
            self.repo_memos.remove(ix);
        }
    }

    /// 仓库从列表里移除了：它（和它里面的子仓库）记的东西不留，各个工作区里记着它刚关掉、
    /// 固定着的也去掉。
    pub(crate) fn forget_repo(&mut self, entry: &RepoEntry) {
        self.repo_memos
            .retain(|memo| memo.repo != *entry && !entry.contains(&memo.repo));
        for view in &mut self.views {
            view.forget(entry);
        }
        if let Some(tabs) = &mut self.tabs {
            tabs.closed.retain(|e| e != entry);
        }
    }
}

/// 名单 `servers` 里连接主机 `id` 要依次经过的跳板机（见 [`Settings::route`]）。
pub(crate) fn route<'a>(servers: &'a [Server], id: &str) -> Vec<&'a Server> {
    let find = |id: &str| servers.iter().find(|server| server.id == id);
    let mut route: Vec<&Server> = Vec::new();
    let mut at = find(id);
    while let Some(jump) = at.and_then(|server| server.jump.as_deref()).and_then(find) {
        // 绕回来了（本机的 kuaid 存的时候就不收，这里只是不死循环）
        if jump.id == id || route.iter().any(|seen| seen.id == jump.id) {
            break;
        }
        route.push(jump);
        at = Some(jump);
    }
    route.reverse();
    route
}

/// 窗口的位置和大小（逻辑像素）。最大化时记的是还原后的位置。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// 登录服务器的方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// 密钥：指定的私钥文件，或者 ssh 默认的那些（`~/.ssh` 里的、ssh-agent、`~/.ssh/config`）
    #[default]
    Key,
    /// 密码，不试密钥
    Password,
}

impl Auth {
    fn is_key(&self) -> bool {
        *self == Auth::Key
    }
}

/// 手机的跳板机：名单里的一台主机，或者远程页的一台主机（不装常驻进程，由存着它的那台登录上去写手机
/// 的公钥）；手机连它用的地址（经端口转发对外时和电脑上的不同）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneJump {
    /// 名单里主机的 id；远程页的主机是存着它的那台（本机是空的）
    pub server: String,
    /// 远程页的主机的 id；None 是 `server` 自己
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    /// 手机连它用的 `地址:端口`；空的是和主机地址一样
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

/// 一台主机，界面读的样子：本机 kuaid 名单里的那几项（[`fr_core::store::Server`]），拼上这台电脑为它
/// 记的偏好（[`HostPrefs`]）。能读写成 JSON 只为 2.1 以前的设置文件（那时名单存在设置里）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// ssh 的目标：`~/.ssh/config` 里的主机别名、`user@host` 或 `ssh://user@host:port`。
    /// 界面上分成主机、用户名、端口三个框填，见 [`Target`]
    pub destination: String,
    /// 另外的地址（[`fr_core::store::Server::also`]）。不在表单里，改别的设置时原样带着
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// 连接时转发本机的 ssh-agent，服务器上的 git 推拉可以用本机的密钥
    #[serde(default)]
    pub forward_agent: bool,
    /// 登录方式。密码、私钥口令不在这里，由本机的 kuaid 存在系统的凭据管理器里
    #[serde(default, skip_serializing_if = "Auth::is_key")]
    pub auth: Auth,
    /// 私钥文件（只在用密钥登录时有用）；空着用 ssh 默认的密钥
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    /// 跳板机：另一台已配置的服务器的 id。连接时先登录它，再从它连到这台；
    /// 它自己也可以有跳板机，见 [`Settings::route`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    /// 初始目录：「打开仓库」「克隆」从这里开始；空着从主目录开始
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_dir: Option<String>,
    /// 「打开仓库」上次打开的仓库所在的目录，下次从这里开始。不在表单里；改了初始目录就清掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dir: Option<String>,
    /// 映射到本机的目录（见 `mapping`）。不在服务器的表单里：加、改、删各是各的，马上存
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mappings: Vec<Mapping>,
    /// 启动 Kuai 时不自动连接这台（表单里是「启动时自动连接」，默认勾着，所以存的是反过来的：
    /// 旧的设置文件里没有这一项，也就是自动连）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual_connect: bool,
    /// 停用：配置留着，不连它（启动时不连、断了不重连、用到它时也不连），启用了才连。主机上的
    /// 终端、定时任务不受影响。不在表单里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    /// 它是哪台机器：它的 kuaid 报的标识（`fr_core::store::machine_id`），有一台主机连上过它就知道，之后不变。不在
    /// 表单里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// 不经 ssh 的：插件给出怎么进去（[`fr_core::store::Reach`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<fr_core::store::Reach>,
}

/// 一个来源自动列出的主机。
#[derive(Debug, Clone, PartialEq)]
struct FoundServers {
    /// `插件/编号`
    id: String,
    /// 一次都还没列过
    pending: bool,
    servers: Vec<Server>,
}

impl FoundServers {
    /// 主机 `id`（`插件.编号.它自己的`）是不是这个来源的。
    fn lists(&self, id: &str) -> bool {
        let own = id.strip_prefix(&self.id.replacen('/', ".", 1));
        own.is_some_and(|rest| rest.starts_with('.'))
    }
}

/// 主机 `id` 是插件自动列出的：编号里有点，自己加的没有。经它连的（`id>…`）只看它。
pub fn auto_listed(id: &str) -> bool {
    id.split('>').next().is_some_and(|id| id.contains('.'))
}

/// 把服务器上的一个目录映射成本机的盘符或文件夹。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub id: String,
    /// 服务器上的目录（完整路径）
    pub(crate) remote: String,
    /// 本机的位置：盘符（`K:`）或者文件夹
    pub(crate) local: String,
    /// 连接服务器后自动映射；否则要在卡片上点「立即映射」
    #[serde(default)]
    pub(crate) auto: bool,
    /// 只读：本机改不了服务器上的东西
    #[serde(default)]
    pub(crate) read_only: bool,
    /// 盘符映射在资源管理器里显示的名称（「名称 (K:)」）；空着显示「服务器名-目录名 (\\kuai)」。
    /// 映射成文件夹的没有这一项
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) name: String,
}

impl Mapping {
    /// 名称最多几个字：资源管理器的卷标最多 32 个字符。
    pub(crate) const MAX_NAME: usize = 32;

    /// 起了名称的盘符映射的名称；没起、映射成文件夹的是 `None`。
    pub(crate) fn drive_name(&self) -> Option<&str> {
        (self.is_drive() && !self.name.trim().is_empty()).then(|| self.name.trim())
    }

    /// 界面上怎么称呼这条映射的本机位置：起了名称的盘符写「名称 (K:)」，和资源管理器里一样；
    /// 没起的写盘符；文件夹写文件夹名。
    pub(crate) fn local_label(&self) -> String {
        match (self.drive_name(), self.is_drive()) {
            (Some(name), _) => format!("{name} ({})", self.local),
            (None, true) => self.local.clone(),
            (None, false) => {
                let path = self.local.trim_end_matches(['/', '\\']);
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
            }
        }
    }

    /// 本机的位置是盘符（`K:`），不是文件夹。
    pub(crate) fn is_drive(&self) -> bool {
        fr_mount::is_drive(&self.local)
    }

    /// 映射出来的根目录在本机怎么写：`K:\`，或者那个文件夹。
    pub fn local_root(&self) -> String {
        match self.is_drive() {
            true => format!("{}\\", self.local),
            false => self.local.clone(),
        }
    }

    /// 服务器上的 `path` 在不在这条映射里；在的话给出它在本机的路径。照主机的规矩比：Windows 主机
    /// （映射的是盘符开头的目录）不分大小写，`\` 和 `/` 都是分隔符；Linux 主机分大小写，`\` 是文件名
    /// 里的字。原来一律把 `\` 当分隔符、分大小写比，和映射盘（`fr-mount`）的规矩不一样。
    pub(crate) fn local_path(&self, path: &str) -> Option<String> {
        let windows_host = {
            let b = self.remote.as_bytes();
            b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
        };
        let clean = |path: &str| {
            let path = match windows_host {
                true => path.replace('\\', "/"),
                false => path.to_string(),
            };
            path.trim_end_matches('/').to_string()
        };
        let (root, path) = (clean(&self.remote), clean(path));
        let rest = match windows_host {
            true => strip_prefix_nocase(&path, &root),
            false => path.strip_prefix(&root),
        };
        let rest = match rest {
            Some("") => "",
            // 根是 `/` 时 root 是空的，path 的开头就是 `/`
            Some(rest) if rest.starts_with('/') => &rest[1..],
            _ => return None,
        };
        // 按本机位置的写法接：盘符、Windows 的文件夹用反斜杠，Linux 的文件夹（`/` 开头）用正斜杠
        let windows = self.is_drive() || !self.local.starts_with('/');
        let base = self.local.trim_end_matches(['\\', '/']);
        Some(match (rest.is_empty(), windows) {
            (true, _) => self.local_root(),
            (false, true) => format!("{base}\\{}", rest.replace('/', "\\")),
            (false, false) => format!("{base}/{rest}"),
        })
    }
}

/// `path` 以 `prefix` 开头（不分大小写）时返回剩下的部分。
fn strip_prefix_nocase<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let mut chars = path.char_indices();
    for want in prefix.chars() {
        let (_, got) = chars.next()?;
        if !got.to_lowercase().eq(want.to_lowercase()) {
            return None;
        }
    }
    Some(chars.next().map_or("", |(at, _)| &path[at..]))
}

/// 这台电脑为一台主机记的。主机本身的设置在本机的 kuaid 那里，各个前端共用；这几项只对这台电脑
/// 的界面有用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostPrefs {
    /// 主机的 id
    pub(crate) id: String,
    /// 「打开仓库」上次打开的仓库所在的目录，下次从这里开始；改了初始目录就清掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_dir: Option<String>,
    /// 映射到本机的目录（见 `mapping`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mappings: Vec<Mapping>,
}

impl HostPrefs {
    fn is_empty(&self) -> bool {
        self.last_dir.is_none() && self.mappings.is_empty()
    }
}

impl From<fr_core::store::Server> for Server {
    fn from(server: fr_core::store::Server) -> Self {
        Server::of(&server, None)
    }
}

impl Server {
    /// 本机 kuaid 名单里的一台，拼上这台电脑为它记的偏好。
    pub(crate) fn of(server: &fr_core::store::Server, prefs: Option<&HostPrefs>) -> Server {
        Server {
            id: server.id.clone(),
            name: server.name.clone(),
            destination: server.destination.clone(),
            also: server.also.clone(),
            forward_agent: server.forward_agent,
            auth: match server.password_auth {
                true => Auth::Password,
                false => Auth::Key,
            },
            identity_file: server.identity_file.clone(),
            jump: server.jump.clone(),
            start_dir: server.start_dir.clone(),
            last_dir: prefs.and_then(|prefs| prefs.last_dir.clone()),
            mappings: prefs
                .map(|prefs| prefs.mappings.clone())
                .unwrap_or_default(),
            manual_connect: server.manual_connect,
            disabled: server.disabled,
            machine: server.machine.clone(),
            reach: server.reach.clone(),
        }
    }

    /// 这台现在这种登录（[`fr_core::secrets::binding_of`]）：存密码时带上，kuaid 照它核对。
    pub fn binding(&self) -> String {
        fr_core::secrets::binding_of(&self.stored())
    }

    /// 存进本机 kuaid 名单的那几项（这台电脑记的偏好不在里面）。用密码登录时填过的私钥文件也留着
    /// （换回密钥登录时还在），连接时不带。
    pub fn stored(&self) -> fr_core::store::Server {
        fr_core::store::Server {
            id: self.id.clone(),
            name: self.name.clone(),
            destination: self.destination.clone(),
            also: self.also.clone(),
            forward_agent: self.forward_agent,
            password_auth: self.auth == Auth::Password,
            identity_file: self.identity_file.clone(),
            jump: self.jump.clone(),
            machine: self.machine.clone(),
            // 主机编号由 kuaid 自己记，改设置时不动它
            codes: Vec::new(),
            start_dir: self.start_dir.clone(),
            manual_connect: self.manual_connect,
            disabled: self.disabled,
            reach: self.reach.clone(),
        }
    }

    /// 「打开仓库」依次试着从哪里开始：上次打开的目录、初始目录，都进不去就是主目录（空串）。
    pub(crate) fn browse_starts(&self) -> Vec<String> {
        let mut starts: Vec<String> = Vec::new();
        for dir in [&self.last_dir, &self.start_dir].into_iter().flatten() {
            if !dir.is_empty() && !starts.contains(dir) {
                starts.push(dir.clone());
            }
        }
        starts.push(String::new());
        starts
    }

    /// 连接时用的私钥文件：用密码登录的不带。
    pub(crate) fn key_file(&self) -> Option<&str> {
        match self.auth {
            Auth::Key => self.identity_file.as_deref(),
            Auth::Password => None,
        }
    }
}

pub use fr_core::ssh::Target;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoEntry {
    /// 所在服务器的 id；本机仓库为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// 仓库根目录；服务器上的是 Linux 路径
    pub path: String,
}

/// 路径的最后一段（`/data/work/` 是 `work`，`/` 是空的）。两种斜杠都认。
pub fn base_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
}

impl RepoEntry {
    /// 目录名。
    pub fn name(&self) -> &str {
        base_name(&self.path)
    }

    /// 是不是同一个仓库。Windows 上的路径不分大小写、正反斜杠：同一个目录有几种写法，kuaid 报上来的
    /// 终端名字是小写、正斜杠的（见 [`fr_core::dir::windows_key`]），没登记过的子仓库的终端就按那种
    /// 写法列着，从会话页打开它时要认得出它就是开着的那个标签页。
    pub fn same_repo(&self, other: &RepoEntry) -> bool {
        self.server == other.server && fr_core::repo_tabs::same_path(&self.path, &other.path)
    }

    /// `other` 是不是在这个仓库的目录下面（同一台机器上、路径以这个仓库的路径加一个斜杠开头）。
    /// Windows 上的路径和 [`Self::same_repo`] 一样不分大小写、正反斜杠：kuaid 报上来的子仓库是小写、
    /// 正斜杠的，原来认不出它在哪个仓库下面（工作区按钮写「未加入工作区」、还能再单独加进去）。
    pub fn contains(&self, other: &RepoEntry) -> bool {
        self.server == other.server && fr_core::repo_tabs::path_contains(&self.path, &other.path)
    }
}

impl fr_core::repo_tabs::TabRepo for RepoEntry {
    fn same_repo(&self, other: &Self) -> bool {
        RepoEntry::same_repo(self, other)
    }

    fn contains(&self, other: &Self) -> bool {
        RepoEntry::contains(self, other)
    }

    fn depth(&self) -> usize {
        self.path.len()
    }
}

/// `%APPDATA%` 下放设置的文件夹。
const DIR: &str = "kuai";
/// 1.2.2 以前产品还叫 fork-remote 时用的文件夹。
const LEGACY_DIR: &str = "fork-remote";
const FILE: &str = "settings.json";

/// 设置文件夹的上一级：Windows 是 `%APPDATA%`；Linux 是 `$XDG_CONFIG_HOME`，没设就是 `~/.config`
/// （和 fr-core 的状态文件同一个文件夹，见 `fr_core::store::path`）。
fn appdata() -> PathBuf {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return env("APPDATA").unwrap_or_else(|| PathBuf::from("."));
    }
    env("XDG_CONFIG_HOME").unwrap_or_else(|| PathBuf::from(fr_core::dir::home()).join(".config"))
}

pub fn file() -> PathBuf {
    if let Some(path) = std::env::var_os("FR_SETTINGS") {
        return path.into();
    }
    appdata().join(DIR).join(FILE)
}

/// 改名以前的设置搬过来：新文件夹里还没有设置、旧文件夹里有的时候才搬，只会发生一次。
fn adopt_legacy(appdata: &std::path::Path) {
    let (old, new) = (appdata.join(LEGACY_DIR), appdata.join(DIR));
    if new.join(FILE).exists() || !old.join(FILE).exists() {
        return;
    }
    // 整个文件夹改名；新文件夹已经在了就改不成，那就只拷设置文件
    if std::fs::rename(&old, &new).is_ok() {
        return;
    }
    let copied =
        std::fs::create_dir_all(&new).and_then(|()| std::fs::copy(old.join(FILE), new.join(FILE)));
    if let Err(err) = copied {
        log::warn!(
            "Could not migrate legacy settings ({}): {err}",
            old.display()
        );
    }
}

/// 读设置时出的问题。原来只写一行日志：设置悄悄回到默认（主机列表、标签页都没了），用户不知道
/// 为什么，也不知道原文件去了哪。启动后在界面上说一声（见 [`LoadIssue::text`]）。
#[derive(Debug, Clone)]
pub enum LoadIssue {
    /// 文件在，读不了（被占用、没权限、不是 UTF-8）：用的是默认设置，这次运行不写它
    Unreadable { path: PathBuf, err: String },
    /// 有几项读不出来（字段的类型不对），用了默认值，别的照读；原文件另存了一份
    Partial { items: Vec<String>, backup: PathBuf },
    /// 整份读不出来，用的是默认设置；原文件另存了一份
    Broken { backup: PathBuf },
    /// 读不出来，也没能另存一份：这次运行不写它，免得把它盖掉
    Kept { path: PathBuf, err: String },
}

impl LoadIssue {
    /// 给用户看的话：出了什么事、原文件在哪、改动存不存。
    pub fn text(&self) -> String {
        match self {
            LoadIssue::Unreadable { path, err } => tf!(
                "无法读取设置文件 {path}（{err}）。本次使用默认设置，改动不保存。",
                path = path.display(),
                err
            ),
            LoadIssue::Partial { items, backup } => tf!(
                "无法读取的设置项已使用默认值：{items}。原文件另存为 {backup}。",
                items = items.join(", "),
                backup = backup.display()
            ),
            LoadIssue::Broken { backup } => tf!(
                "无法读取设置文件，已使用默认设置。原文件另存为 {backup}。",
                backup = backup.display()
            ),
            LoadIssue::Kept { path, err } => tf!(
                "无法读取或备份设置文件 {path}（{err}）。本次使用默认设置，改动不保存。",
                path = path.display(),
                err
            ),
        }
    }
}

/// 这次运行不写设置文件：它读不了，或者坏了又没能另存一份，写了就把原来的盖掉了。
static READ_ONLY: AtomicBool = AtomicBool::new(false);

/// 锁不上设置文件时的原因（见 [`hold_writes`]）。
static UNLOCKED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 锁不上设置文件（见 `instance::claim`）：不知道有没有别的 Kuai 在用同一份，这次运行不写它，
/// 免得互相覆盖。
pub fn hold_writes(err: &str) {
    let _ = UNLOCKED.set(err.to_string());
}

/// 这次运行不写设置文件（见 [`READ_ONLY`]、[`hold_writes`]）。
pub(crate) fn read_only() -> bool {
    READ_ONLY.load(Ordering::Relaxed) || UNLOCKED.get().is_some()
}

/// 读设置。没有设置文件（新装）是默认设置，不算出问题。
pub fn load() -> (Settings, Option<LoadIssue>) {
    if std::env::var_os("FR_SETTINGS").is_none() {
        adopt_legacy(&appdata());
    }
    let path = file();
    let unreadable = |err: String| {
        log::warn!("Could not read settings file {}: {err}", path.display());
        READ_ONLY.store(true, Ordering::Relaxed);
        let issue = LoadIssue::Unreadable {
            path: path.clone(),
            err,
        };
        (Settings::default(), Some(issue))
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return (Settings::default(), None);
        }
        Err(err) => return unreadable(err.to_string()),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return unreadable(tr("非 UTF-8 文本").to_string());
    };
    let err = match parse(&text) {
        Ok(settings) => return (settings, None),
        Err(err) => err,
    };
    log::warn!("Could not parse settings file: {err}");
    let lenient = parse_lenient(&text);
    // 原文件另存一份（复制，不改名：读得出来的那些项接着用，存盘时才盖掉它）
    let backup = path.with_extension(format!(
        "json.broken-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    if let Err(copy) = std::fs::copy(&path, &backup) {
        log::warn!(
            "Could not back up settings to {copy}. Settings will not be written during this run"
        );
        READ_ONLY.store(true, Ordering::Relaxed);
        let issue = LoadIssue::Kept {
            path: path.clone(),
            err: copy.to_string(),
        };
        let settings = lenient.map(|(settings, _)| settings).unwrap_or_default();
        return (settings, Some(issue));
    }
    log::warn!("Backed up settings to {}", backup.display());
    match lenient {
        Some((settings, items)) => (settings, Some(LoadIssue::Partial { items, backup })),
        None => (Settings::default(), Some(LoadIssue::Broken { backup })),
    }
}

/// 解析设置文件的内容。
///
/// 1.1 以前的设置文件里没有语言这一项：那时界面只有中文，升级上来的保持中文，不因为系统的
/// 显示语言是英文就突然换成英文界面。没有设置文件（新装）才跟随系统。
fn parse(text: &str) -> serde_json::Result<Settings> {
    let mut settings: Settings = serde_json::from_str(text)?;
    let has_language = serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|value| value.get("language").is_some());
    if !has_language {
        settings.language = Language::Chinese;
    }
    settings.normalize();
    Ok(settings)
}

/// 整份读不出来（多半是某一项的类型不对：手改坏了，或者旧版本读到了新格式）时一项一项地读：
/// 读得出来的项照用，读不出来的用默认值；列表（主机、标签页这些）里读不出来的那几个丢掉，别的
/// 留着。返回读出来的设置和读坏了的项的名字。连 JSON 都不是时是 None。
fn parse_lenient(text: &str) -> Option<(Settings, Vec<String>)> {
    use serde_json::Value;
    let Value::Object(file) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    let Value::Object(mut merged) = serde_json::to_value(Settings::default()).ok()? else {
        return None;
    };
    let fits = |map: &serde_json::Map<String, Value>| {
        serde_json::from_value::<Settings>(Value::Object(map.clone())).is_ok()
    };
    let has_language = file.contains_key("language");
    let mut bad = Vec::new();
    for (key, value) in file {
        let mut trial = merged.clone();
        trial.insert(key.clone(), value.clone());
        if fits(&trial) {
            merged = trial;
            continue;
        }
        bad.push(key.clone());
        let Value::Array(items) = value else {
            continue;
        };
        let mut kept: Vec<Value> = Vec::new();
        for item in items {
            let mut trial = merged.clone();
            let mut list = kept.clone();
            list.push(item.clone());
            trial.insert(key.clone(), Value::Array(list));
            if fits(&trial) {
                kept.push(item);
            }
        }
        merged.insert(key, Value::Array(kept));
    }
    let mut settings: Settings = serde_json::from_value(Value::Object(merged)).ok()?;
    if !has_language {
        settings.language = Language::Chinese;
    }
    settings.normalize();
    Some((settings, bad))
}

/// 先写临时文件、刷到盘上再改名：写到一半退出、断电也不会留下坏文件（原来不刷盘，NTFS 上改名
/// 可能先落盘，重启后是个空文件，下次读又回到默认设置）。读设置时出了问题、这次运行不写它的，
/// 返回出错。
pub(crate) fn save(settings: &Settings) -> Result<()> {
    if READ_ONLY.load(Ordering::Relaxed) {
        anyhow::bail!(tr("设置文件读取失败，本次改动不保存。"));
    }
    if let Some(err) = UNLOCKED.get() {
        anyhow::bail!(tf!("无法锁定设置文件（{err}），本次改动不保存。", err));
    }
    let path = file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| tf!("创建目录失败：{dir}", dir = dir.display()))?;
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let written = (|| {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(settings)?)?;
        file.sync_all()
    })();
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| tf!("保存设置失败：{tmp}", tmp = tmp.display()));
    }
    std::fs::rename(&tmp, &path).with_context(|| tf!("保存设置失败：{path}", path = path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 没选过更新通道的_装着预览版接着收预览版() {
        assert_eq!(UpdateChannel::of("2.25.0"), None);
        let preview = UpdateChannel::of("2.25.0-preview.3");
        assert_eq!(preview, Some(UpdateChannel::Preview));
    }

    #[test]
    fn 仓库换了写法_标签的固定和先后跟着换() {
        let at = |server: &str, path: &str| RepoEntry {
            server: Some(server.to_string()),
            path: path.to_string(),
        };
        let mut order = TabOrder {
            pinned: vec![at("a>b", "/r"), at("a>b", "/r/sub"), at("b", "/r")],
            order: vec![at("x", "/y"), at("a>b", "/r2")],
        };
        assert!(order.remap(&at("a>b", "/r"), &at("b", "/r")));
        // 已经有新写法的去掉旧的；子仓库跟着换；/r2 不是 /r 下面的，不动
        assert_eq!(order.pinned, [at("b", "/r"), at("b", "/r/sub")]);
        assert_eq!(order.order, [at("x", "/y"), at("a>b", "/r2")]);
        assert!(!order.remap(&at("q", "/r"), &at("b", "/r")));
    }

    #[test]
    fn 设置里有几项读不出来_别的照读() {
        let text = r#"{
            "language": "en",
            "servers": [
                {"id": "a", "name": "A", "destination": "user@a"},
                {"id": "b", "name": 5, "destination": "user@b"}
            ],
            "auto_fetch_minutes": "10",
            "diff_split": true
        }"#;
        assert!(parse(text).is_err(), "整份读是读不出来的");
        let (settings, bad) = parse_lenient(text).unwrap();
        assert_eq!(settings.language, Language::English);
        let ids: Vec<&str> = (settings.old_servers.iter())
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["a"], "读不出来的那台丢掉，别的留着");
        assert!(settings.diff_split);
        assert_eq!(
            settings.auto_fetch_minutes,
            Settings::default().auto_fetch_minutes
        );
        assert_eq!(bad, ["servers", "auto_fetch_minutes"]);
        // 没有语言这一项的老设置还是中文
        let (old, _) = parse_lenient(r#"{"auto_fetch_minutes": "x"}"#).unwrap();
        assert_eq!(old.language, Language::Chinese);
        // 连 JSON 都不是
        assert!(parse_lenient("{oops").is_none());
    }

    #[test]
    fn 同一个仓库的几种写法() {
        let at = |server: Option<&str>, path: &str| RepoEntry {
            server: server.map(str::to_string),
            path: path.into(),
        };
        let tab = at(None, r"D:\Work\Kuai\sub");
        assert!(tab.same_repo(&at(None, "d:/work/kuai/sub")), "kuaid 的写法");
        assert!(!tab.same_repo(&at(None, "d:/work/kuai/sub2")));
        assert!(
            !tab.same_repo(&at(Some("sa"), "d:/work/kuai/sub")),
            "别的电脑"
        );
        // Linux 上的路径分大小写
        assert!(!at(Some("sb"), "/data/Repo").same_repo(&at(Some("sb"), "/data/repo")));
        assert!(at(Some("sb"), "/data/repo").same_repo(&at(Some("sb"), "/data/repo")));
    }

    #[test]
    fn 子目录的几种写法() {
        let at = |server: Option<&str>, path: &str| RepoEntry {
            server: server.map(str::to_string),
            path: path.into(),
        };
        let root = at(None, r"D:\Work\Kuai");
        assert!(root.contains(&at(None, r"D:\Work\Kuai\sub")));
        assert!(root.contains(&at(None, "d:/work/kuai/sub")), "kuaid 的写法");
        assert!(!root.contains(&at(None, "d:/work/kuai")), "它自己不算");
        assert!(
            !root.contains(&at(None, "d:/work/kuai2/sub")),
            "按一段一段比"
        );
        assert!(
            !root.contains(&at(Some("sa"), "d:/work/kuai/sub")),
            "别的电脑"
        );
        assert!(at(None, r"D:\").contains(&at(None, "d:/x")));
        // Linux 上的路径分大小写
        assert!(at(Some("sb"), "/data/repo").contains(&at(Some("sb"), "/data/repo/sub")));
        assert!(!at(Some("sb"), "/data/Repo").contains(&at(Some("sb"), "/data/repo/sub")));
    }

    #[test]
    fn 仓库名取最后一级目录() {
        let name = |path: &str| {
            RepoEntry {
                server: None,
                path: path.into(),
            }
            .name()
            .to_string()
        };
        assert_eq!(name(r"C:\work\kuai"), "kuai");
        assert_eq!(name("/data/workspaces/big-repo/"), "big-repo");
        assert_eq!(name("repo"), "repo");
        assert_eq!(base_name("/"), "");
        assert_eq!(base_name("C:/"), "C:");
    }

    #[test]
    fn 盘符映射的共享名和资源管理器里的名称() {
        let mapping = |id: &str, remote: &str, local: &str| Mapping {
            id: id.into(),
            remote: remote.into(),
            local: local.into(),
            ..Mapping::default()
        };
        let server = |id: &str, name: &str, mappings: Vec<Mapping>| Server {
            id: id.into(),
            name: name.into(),
            mappings,
            ..Server::default()
        };
        let settings = Settings {
            servers: vec![
                server("a", "devbox", vec![mapping("m1", "/data/src", "K:")]),
                server("b", "测试机", vec![mapping("m2", "/data/src", "L:")]),
                server("c", "开发机", vec![mapping("m3", "/home/me/src", "M:")]),
                server("d", "devbox", vec![mapping("m4", "/", r"C:\Kuai\root")]),
            ],
            ..Settings::default()
        };
        let names = |ix: usize| {
            let server = &settings.servers[ix];
            settings.explorer_name(server, &server.mappings[0])
        };
        // 英文的名字：网络路径里原样，资源管理器显示「devbox-src (\\kuai) (K:)」，不用另写名称
        assert_eq!(names(0), ("devbox-src".into(), None));
        // 两台中文名的服务器都变成「----src」：加上是第几条，各不相同；名称写回原来的中文
        assert_eq!(names(1), ("----src-2".into(), Some("测试机-src-2".into())));
        assert_eq!(names(2), ("----src-3".into(), Some("开发机-src-3".into())));
        // 映射成文件夹的没有名称
        assert_eq!(names(3).1, None);
        // 起了名称用名称
        let mut named = settings.servers[1].mappings[0].clone();
        named.name = "源码".into();
        assert_eq!(
            settings.explorer_name(&settings.servers[1], &named),
            ("----src-2".into(), Some("源码".into()))
        );
    }

    #[test]
    fn 工作区的仓库清单() {
        let repo = |path: &str| RepoEntry {
            server: None,
            path: path.into(),
        };
        // 旧设置里没有清单：开着的、刚关掉的补进去
        let old = r#"{"repos":[{"path":"a"},{"path":"b"},{"path":"c"},{"path":"d"}],
            "workspaces":[{"name":"w","tabs":[{"path":"a"},{"path":"b"}],"active":2,
            "closed":[{"path":"c"}]}]}"#;
        let mut settings: Settings = serde_json::from_str(old).unwrap();
        settings.normalize();
        let group = &settings.workspaces[0];
        assert_eq!(group.repos, [repo("a"), repo("b"), repo("c")]);

        // 仓库从列表里去掉了：清单里也没有；固定的排最前，选中的还是原来那个
        settings.repos.retain(|r| r.path != "c");
        settings.workspaces[0].pinned = vec![repo("b"), repo("不存在")];
        settings.normalize();
        let group = &settings.workspaces[0];
        assert_eq!(group.repos, [repo("a"), repo("b")]);
        assert_eq!(group.pinned, [repo("b")]);
        assert_eq!(group.tabs, [repo("b"), repo("a")]);
        assert_eq!(group.active, 1);
    }

    #[test]
    fn 改名以前的设置搬到新文件夹() {
        let root = std::env::temp_dir().join(format!("kuai-test-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join(LEGACY_DIR), root.join(DIR));

        // 两边都没有：什么也不做
        std::fs::create_dir_all(&root).unwrap();
        adopt_legacy(&root);
        assert!(!new.exists());

        // 只有旧的：整个文件夹搬过来
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(FILE), "旧的").unwrap();
        adopt_legacy(&root);
        assert_eq!(std::fs::read_to_string(new.join(FILE)).unwrap(), "旧的");
        assert!(!old.exists());

        // 新的已经有设置：旧的再出现也不覆盖
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(FILE), "又一份旧的").unwrap();
        adopt_legacy(&root);
        assert_eq!(std::fs::read_to_string(new.join(FILE)).unwrap(), "旧的");

        // 新文件夹在、里面没有设置：只拷设置文件
        std::fs::remove_file(new.join(FILE)).unwrap();
        adopt_legacy(&root);
        assert_eq!(
            std::fs::read_to_string(new.join(FILE)).unwrap(),
            "又一份旧的"
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn 旧版本的标签页挪进第一个工作区() {
        let old = r#"{"repos":[{"path":"C:/a"}],"open_tabs":[{"path":"C:/a"}],"active_tab":1,"theme":"dark"}"#;
        let mut settings: Settings = serde_json::from_str(old).unwrap();
        settings.normalize();
        assert_eq!(settings.workspaces.len(), 1);
        assert_eq!(settings.workspaces[0].tabs.len(), 1);
        assert_eq!(settings.workspaces[0].active, 1);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.light_theme, "light");
        // 写回去以后没有旧字段，再读一遍结果一样
        let text = serde_json::to_string(&settings).unwrap();
        assert!(!text.contains("open_tabs"));
        let mut again: Settings = serde_json::from_str(&text).unwrap();
        again.normalize();
        assert_eq!(again.workspaces, settings.workspaces);
    }

    #[test]
    fn 仓库记的东西跟着仓库走() {
        let repo = |path: &str| RepoEntry {
            server: None,
            path: path.into(),
        };
        let mut settings = Settings {
            repos: vec![repo("C:/a"), repo("C:/b")],
            ..Settings::default()
        };
        settings.edit_memo(&repo("C:/a"), |memo| {
            memo.hidden_refs.push("refs/heads/wip".into());
            for n in 0..12 {
                memo.remember_message(&format!("说明 {n}"));
            }
            memo.remember_message("说明 5");
            memo.remember_message("  ");
        });
        let memo = settings.memo(&repo("C:/a")).unwrap();
        assert_eq!(memo.recent_messages.len(), RepoMemo::MAX_MESSAGES);
        assert_eq!(memo.recent_messages[0], "说明 5");
        assert_eq!(memo.recent_messages[1], "说明 11");
        assert_eq!(
            memo.recent_messages
                .iter()
                .filter(|m| *m == "说明 5")
                .count(),
            1
        );
        // 存一遍再读回来还在
        let text = serde_json::to_string(&settings).unwrap();
        let again = super::parse(&text).unwrap();
        assert_eq!(again.repo_memos, settings.repo_memos);
        // 改完是空的就不留；仓库从列表里移除以后也不留
        settings.edit_memo(&repo("C:/b"), |_| {});
        assert!(settings.memo(&repo("C:/b")).is_none());
        settings.forget_repo(&repo("C:/a"));
        assert!(settings.repo_memos.is_empty());
    }

    #[test]
    fn 子仓库记的东西跟着根仓库留着() {
        let repo = |path: &str| RepoEntry {
            server: None,
            path: path.into(),
        };
        let mut settings = Settings {
            repos: vec![repo(r"C:\a")],
            ..Settings::default()
        };
        let hide = |memo: &mut RepoMemo| memo.hidden_refs.push("refs/heads/wip".into());
        // 子仓库不在仓库列表里；仓库列表保存在各台电脑上，这里也不知道全不全：都照样留着
        settings.edit_memo(&repo(r"C:\a\packages\plugin-x"), hide);
        settings.edit_memo(&repo(r"C:\ab"), hide);
        settings.normalize();
        assert!(settings.memo(&repo(r"C:\a\packages\plugin-x")).is_some());
        assert!(settings.memo(&repo(r"C:\ab")).is_some());
        let server = RepoEntry {
            server: Some("s1".into()),
            path: "/srv/a/plugin".into(),
        };
        assert!(!repo("/srv/a").contains(&server));
        assert!(!repo("/srv/a").contains(&repo("/srv/a")));
        // 根仓库移除以后，它里面的子仓库记的也不留；名字只是以根仓库的名字开头的不算在它里面
        settings.forget_repo(&repo(r"C:\a"));
        assert!(settings.memo(&repo(r"C:\a\packages\plugin-x")).is_none());
        assert!(settings.memo(&repo(r"C:\ab")).is_some());
    }

    #[test]
    fn 服务器上的路径在本机怎么写() {
        let map = |remote: &str, local: &str| Mapping {
            remote: remote.into(),
            local: local.into(),
            ..Mapping::default()
        };
        let drive = map("/data/work", "K:");
        assert!(drive.is_drive());
        assert_eq!(drive.local_root(), r"K:\");
        assert_eq!(drive.local_path("/data/work").as_deref(), Some(r"K:\"));
        assert_eq!(drive.local_path("/data/work/").as_deref(), Some(r"K:\"));
        assert_eq!(
            drive.local_path("/data/work/app/src/main.rs").as_deref(),
            Some(r"K:\app\src\main.rs")
        );
        // 名字只是开头一样的不算在里面
        assert_eq!(drive.local_path("/data/workspace/x"), None);
        assert_eq!(drive.local_path("/data"), None);

        let folder = map("/var/log/app/", r"C:\Users\me\Kuai\logs");
        assert!(!folder.is_drive());
        assert_eq!(folder.local_root(), r"C:\Users\me\Kuai\logs");
        assert_eq!(
            folder.local_path("/var/log/app/today.log").as_deref(),
            Some(r"C:\Users\me\Kuai\logs\today.log")
        );
        // 映射的是根目录
        let root = map("/", "M:");
        assert_eq!(root.local_path("/").as_deref(), Some(r"M:\"));
        assert_eq!(
            root.local_path("/etc/hosts").as_deref(),
            Some(r"M:\etc\hosts")
        );
        // Windows 服务器：反斜杠、正斜杠都认，不分大小写，接的时候保留原来的写法
        let windows = map(r"D:\repos", "N:");
        assert_eq!(
            windows.local_path("D:/repos/kuai").as_deref(),
            Some(r"N:\kuai")
        );
        assert_eq!(
            windows.local_path(r"d:\Repos\Kuai\README.md").as_deref(),
            Some(r"N:\Kuai\README.md")
        );
        assert_eq!(windows.local_path(r"D:\repository"), None);
        // Linux 上映射成的文件夹：正斜杠
        let linux = map("/srv/app", "/home/me/Kuai/app/");
        assert!(!linux.is_drive());
        assert_eq!(linux.local_root(), "/home/me/Kuai/app/");
        assert_eq!(
            linux.local_path("/srv/app/src/main.rs").as_deref(),
            Some("/home/me/Kuai/app/src/main.rs")
        );
        // Linux 服务器：反斜杠是文件名里的字（`/srv` 下名为 `app\docs` 的文件），分大小写
        assert_eq!(linux.local_path(r"/srv/app\docs"), None);
        assert_eq!(linux.local_path("/srv/App/src"), None);

        // 映射记在这台电脑为主机记的偏好里：存了再读回来一样，没起名称的不写进文件
        let mut settings = Settings::default();
        settings.edit_host_pref("s1", |prefs| {
            prefs.mappings.push(Mapping {
                id: "m1".into(),
                auto: true,
                ..drive
            })
        });
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(super::parse(&text).unwrap().host_prefs, settings.host_prefs);
        let prefs = serde_json::to_string(&settings.host_prefs).unwrap();
        assert!(!prefs.contains("\"name\""), "{prefs}");
        // 没记东西的主机不占地方
        settings.edit_host_pref("s1", |prefs| prefs.mappings.clear());
        assert!(settings.host_prefs.is_empty());
        assert!(
            !serde_json::to_string(&settings)
                .unwrap()
                .contains("host_prefs")
        );
    }

    fn listed(id: &str) -> fr_core::store::Server {
        fr_core::store::Server {
            id: id.into(),
            name: id.into(),
            destination: format!("root@{id}"),
            ..Default::default()
        }
    }

    #[test]
    fn 自动列出的主机_来源列过才算没有了() {
        let found = |pending: bool, ids: &[&str]| fr_core::store::Found {
            id: "nest/list".into(),
            pending,
            servers: ids.iter().map(|id| listed(id)).collect(),
            ..Default::default()
        };
        let mut settings = Settings::default();
        let (a, b) = ("nest.list.a", "nest.list.b");
        // 名单还没读到：说不准；自己加的编号里没有点，不等来源
        assert!(!settings.surely_gone(a) && settings.surely_gone("s1"));
        assert!(settings.set_found(&[found(true, &[])]));
        assert!(!settings.surely_gone(a));
        assert!(settings.set_found(&[found(false, &[a, b])]));
        assert!(settings.server(a).is_some() && !settings.surely_gone(a));
        assert_eq!(settings.every_server().count(), 2);
        assert!(settings.servers().is_empty(), "自己加的名单里没有它们");
        // kuaid 重启了、还没列：留着上次的
        assert!(settings.set_found(&[found(true, &[])]));
        assert!(settings.server(b).is_some());
        assert!(!settings.set_found(&[found(true, &[])]), "没变");
        // 列成了却没有它、来源没了
        settings.set_found(&[found(false, &[b])]);
        assert!(settings.surely_gone(a) && !settings.surely_gone(b));
        settings.set_found(&[]);
        assert!(settings.surely_gone(b));
    }

    #[test]
    fn 主机名单是本机_kuaid_的那份拼上这台电脑记的偏好() {
        let mut settings = Settings::default();
        assert!(settings.servers().is_empty());
        let password = fr_core::store::Server {
            password_auth: true,
            jump: Some("s1".into()),
            start_dir: Some("/data".into()),
            manual_connect: true,
            disabled: true,
            machine: Some("m".into()),
            ..listed("s2")
        };
        // 头一次读到算变了（哪怕是空的：这以后才按名单清理）
        assert!(Settings::default().set_servers(&[], true));
        assert!(settings.set_servers(&[listed("s1"), password.clone()], true));
        assert!(!settings.set_servers(&[listed("s1"), password.clone()], true));
        let s2 = settings.server("s2").unwrap().clone();
        assert_eq!(s2.auth, Auth::Password);
        assert_eq!(s2.jump.as_deref(), Some("s1"));
        assert!(s2.manual_connect && s2.disabled);
        // 转回去还是那一份
        assert_eq!(s2.stored(), password);
        assert_eq!(settings.server("s1").unwrap().stored(), listed("s1"));
        // 用密码登录时填过的私钥文件留在名单里（换回密钥登录时还在），连接时不带
        let with_key = Server {
            identity_file: Some("C:/keys/id".into()),
            ..s2.clone()
        };
        assert_eq!(
            with_key.stored().identity_file.as_deref(),
            Some("C:/keys/id")
        );
        assert_eq!(with_key.key_file(), None);
        assert_eq!(Server::of(&with_key.stored(), None), with_key);

        // 偏好：改了界面读的那份马上跟着变，名单再读到时还在
        settings.edit_host_pref("s1", |prefs| prefs.last_dir = Some("/data/src".into()));
        assert_eq!(
            settings.server("s1").unwrap().last_dir.as_deref(),
            Some("/data/src")
        );
        let renamed = fr_core::store::Server {
            name: "开发机".into(),
            ..listed("s1")
        };
        assert!(settings.set_servers(&[renamed, password.clone()], true));
        let s1 = settings.server("s1").unwrap();
        assert_eq!(
            (s1.name.as_str(), s1.last_dir.as_deref()),
            ("开发机", Some("/data/src"))
        );
        // 这边刚移除、还没存成：偏好先留着；没存成主机回来了，偏好还在
        let back = [listed("s1"), password.clone()];
        assert!(settings.set_servers(std::slice::from_ref(&password), false));
        assert!(settings.host_pref("s1").is_some());
        assert!(settings.set_servers(&back, true));
        assert_eq!(
            settings.server("s1").unwrap().last_dir.as_deref(),
            Some("/data/src")
        );
        // 存成了（名单没再变）：这时才清
        assert!(settings.set_servers(std::slice::from_ref(&password), false));
        assert!(settings.set_servers(&[password], true));
        assert!(settings.host_pref("s1").is_none());
        // 主机移除了：它的偏好不留
        assert!(settings.set_servers(&[], true));
        assert!(settings.host_prefs.is_empty());
    }

    #[test]
    fn 两台主机并成一条_记在它名下的跟着换() {
        let mut settings = Settings::default();
        settings.set_servers(&[listed("s1"), listed("s2")], true);
        settings.host = "s2".into();
        settings.current.machine = "s2>x".into();
        settings.edit_host_pref("s2", |prefs| prefs.last_dir = Some("/data".into()));
        settings.used_machines = vec!["s2".into(), "s1".into()];
        settings.folded_subs = vec![RepoEntry {
            server: Some("s2".into()),
            path: "/srv/s2".into(),
        }];
        settings.rename_server("s2", "s1");
        assert_eq!(settings.host, "s1");
        assert_eq!(settings.current.machine, "s1>x");
        assert_eq!(settings.used_machines, ["s1", "s1"]);
        let sub = &settings.folded_subs[0];
        assert_eq!(
            (sub.server.as_deref(), sub.path.as_str()),
            (Some("s1"), "/srv/s2")
        );
        // 名单还是读到的那份，换上新的以后照常
        assert_eq!(settings.servers().len(), 2);
        settings.set_servers(&[listed("s1")], true);
        assert_eq!(settings.used_machines, ["s1"]);
        assert_eq!(
            settings.server("s1").unwrap().last_dir.as_deref(),
            Some("/data")
        );
    }

    #[test]
    fn 旧设置里的主机名单_目录和映射挪进偏好_交出去以前都留着() {
        let old = r#"{"servers":[
            {"id":"s1","name":"dev","destination":"root@dev","last_dir":"/data",
             "mappings":[{"id":"m1","remote":"/data/work","local":"K:","auto":true}]},
            {"id":"s2","name":"box","destination":"root@box","auth":"password","start_dir":"/srv"}],
            "merged_servers":["s1","s2"],
            "tabs":{"repos":[{"server":"s2","path":"/srv/app"}]}}"#;
        let mut settings = super::parse(old).unwrap();
        assert!(settings.servers().is_empty(), "名单在本机的 kuaid 那里");
        let ids: Vec<&str> = settings
            .old_servers()
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s1", "s2"]);
        // 上次打开的目录、映射挪进偏好，旧名单里不再带；没记东西的那台没有偏好
        assert_eq!(settings.host_prefs.len(), 1);
        let prefs = settings.host_pref("s1").unwrap();
        assert_eq!(prefs.last_dir.as_deref(), Some("/data"));
        assert_eq!(prefs.mappings.len(), 1);
        assert!(prefs.mappings[0].auto);
        assert!(
            (settings.old_servers().iter())
                .all(|server| server.last_dir.is_none() && server.mappings.is_empty())
        );
        // 交给本机 kuaid 的那几项
        let stored = settings.old_servers()[1].stored();
        assert!(stored.password_auth);
        assert_eq!(stored.start_dir.as_deref(), Some("/srv"));

        // 还没交出去（这次没交成）：存下来旧名单还在，读回来偏好不重复挪
        let text = serde_json::to_string(&settings).unwrap();
        let again = super::parse(&text).unwrap();
        assert_eq!(again.old_servers(), settings.old_servers());
        assert_eq!(again.host_prefs, settings.host_prefs);
        // 本机 kuaid 的名单里还没有它们时，它们名下记的东西照样留着
        settings.set_servers(&[], true);
        assert_eq!(settings.host_prefs.len(), 1);
        assert_eq!(settings.merged_servers, ["s1", "s2"]);
        assert_eq!(settings.tabs().repos.len(), 1);

        // 交成了：设置里不再有旧名单；之后按本机 kuaid 的名单清理
        settings.old_servers_handed();
        assert!(
            !serde_json::to_string(&settings)
                .unwrap()
                .contains("\"servers\"")
        );
        settings.set_servers(&[listed("s1")], true);
        settings.normalize();
        assert_eq!(settings.merged_servers, ["s1"]);
        assert!(settings.tabs().repos.is_empty());
        assert_eq!(settings.server("s1").unwrap().mappings.len(), 1);
    }

    #[test]
    fn 映射的名称() {
        let map = |local: &str, name: &str| Mapping {
            remote: "/data/work".into(),
            local: local.into(),
            name: name.into(),
            ..Mapping::default()
        };
        // 盘符：起了名称写成资源管理器里的样子，没起写盘符
        assert_eq!(map("K:", "项目").drive_name(), Some("项目"));
        assert_eq!(map("K:", "项目").local_label(), "项目 (K:)");
        assert_eq!(map("K:", "").local_label(), "K:");
        assert_eq!(map("K:", "  ").drive_name(), None);
        // 文件夹没有名称这一项，写文件夹名
        assert_eq!(map(r"C:\Users\me\Kuai\logs", "日志").drive_name(), None);
        assert_eq!(map(r"C:\Users\me\Kuai\logs", "").local_label(), "logs");
        // 旧的映射没有名称
        let old = r#"{"id":"m1","remote":"/data","local":"K:"}"#;
        assert_eq!(serde_json::from_str::<Mapping>(old).unwrap().name, "");
    }

    #[test]
    fn 旧设置里的服务器按密钥登录() {
        let old = r#"{"servers":[{"id":"s1","name":"dev","destination":"root@dev"}]}"#;
        let settings = super::parse(old).unwrap();
        assert_eq!(settings.old_servers[0].auth, Auth::Key);
        assert_eq!(settings.old_servers[0].identity_file, None);
        // 默认值不写进文件
        let text = serde_json::to_string(&settings.old_servers[0]).unwrap();
        assert!(
            !text.contains("auth") && !text.contains("identity_file"),
            "{text}"
        );

        let server = Server {
            auth: Auth::Password,
            identity_file: Some("C:/keys/id".into()),
            ..settings.old_servers[0].clone()
        };
        let text = serde_json::to_string(&server).unwrap();
        assert!(text.contains(r#""auth":"password""#), "{text}");
        // 用密码登录的，连接时不带私钥文件
        assert_eq!(server.key_file(), None);
        let again: Server = serde_json::from_str(&text).unwrap();
        assert_eq!(again, server);
    }

    #[test]
    fn 打开仓库从上次的目录开始_没有就用初始目录() {
        let mut server = Server::default();
        assert_eq!(server.browse_starts(), [""]);
        server.start_dir = Some("/data/workspaces".into());
        assert_eq!(server.browse_starts(), ["/data/workspaces", ""]);
        server.last_dir = Some("/data/build/src".into());
        assert_eq!(
            server.browse_starts(),
            ["/data/build/src", "/data/workspaces", ""]
        );
        // 两个一样时只试一次
        server.last_dir = server.start_dir.clone();
        assert_eq!(server.browse_starts(), ["/data/workspaces", ""]);
        // 没设的不写进文件
        let text = serde_json::to_string(&Server::default()).unwrap();
        assert!(
            !text.contains("start_dir") && !text.contains("last_dir"),
            "{text}"
        );
    }

    #[test]
    fn 旧的仓库页卡片收起记录读的时候忽略() {
        // 1.16 以前仓库页「全部仓库」里卡片的收起、展开和「全部仓库」展没展开记在这几项里，
        // 改成服务器页以后不要了：照样能读，存的时候不再写
        let old = r#"{"collapsed_cards":["local"],"expanded_cards":["s1"],
            "layout":{"all_repos":true,"sidebar":300.0}}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.layout.sidebar, Some(300.0));
        let text = serde_json::to_string(&settings).unwrap();
        assert!(
            !text.contains("_cards") && !text.contains("all_repos"),
            "{text}"
        );
    }

    #[test]
    fn 跳板机按顺序排成一条路_不能绕圈() {
        let server = |id: &str, jump: Option<&str>| Server {
            id: id.into(),
            name: id.into(),
            destination: id.into(),
            jump: jump.map(str::to_string),
            ..Server::default()
        };
        let mut settings = Settings {
            servers: vec![
                server("bastion", None),
                server("inner", Some("bastion")),
                server("dev", Some("inner")),
                server("alone", None),
            ],
            ..Settings::default()
        };
        let ids = |settings: &Settings, id: &str| -> Vec<String> {
            settings.route(id).iter().map(|s| s.id.clone()).collect()
        };
        // 从本机出发先到的排前面
        assert_eq!(ids(&settings, "dev"), ["bastion", "inner"]);
        assert_eq!(ids(&settings, "inner"), ["bastion"]);
        assert!(ids(&settings, "bastion").is_empty());
        let users: Vec<&str> = settings
            .jump_users("bastion")
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(users, ["inner"]);
        // 不能选自己、不存在的、经自己连接的；新服务器（还没有 id）谁都可以选
        assert!(!settings.can_jump("bastion", "bastion"));
        assert!(!settings.can_jump("bastion", "nope"));
        assert!(!settings.can_jump("bastion", "dev"));
        assert!(!settings.can_jump("inner", "dev"));
        // 用插件接入的（不经 SSH）不能当跳板机
        settings.servers[3].reach = Some(fr_core::store::Reach::default());
        assert!(!settings.can_jump("bastion", "alone"));
        settings.servers[3].reach = None;
        assert!(settings.can_jump("alone", "dev"));
        assert!(settings.can_jump("dev", "alone"));
        assert!(settings.can_jump("", "dev"));
        // 绕成圈的、指向不存在的主机的（本机的 kuaid 存的时候就不收，这里只是不死循环）
        settings.servers[0].jump = Some("dev".into());
        settings.servers[3].jump = Some("gone".into());
        assert!(settings.route("dev").len() <= 3);
        assert!(ids(&settings, "alone").is_empty());
    }

    #[test]
    fn 终端设置的默认值和以前写死的一样_不写进文件() {
        use super::{RightClick, TerminalCursor, TerminalSettings};
        let settings = Settings::default();
        let terminal = &settings.terminal;
        assert_eq!(terminal.font, TerminalSettings::DEFAULT_FONT);
        assert_eq!(terminal.font_size, 13.);
        // 1.9 以前行高写死 16 像素
        assert_eq!(terminal.cell_height(), 16.);
        assert_eq!(terminal.cursor, TerminalCursor::Block);
        assert!(!terminal.cursor_blink && !terminal.copy_on_select);
        assert_eq!(terminal.scrollback, 10_000);
        assert_eq!(terminal.right_click, RightClick::Paste);
        let text = serde_json::to_string(&settings).unwrap();
        assert!(!text.contains("\"terminal\":"), "{text}");
        // 旧设置文件没有这一项：取默认值
        let old = super::parse(r#"{"servers":[],"repos":[]}"#).unwrap();
        assert_eq!(old.terminal, TerminalSettings::default());
        // 只写了几项的：别的取默认值；写了别的数的收到范围里、最近的一档
        let partial = super::parse(
            r#"{"terminal":{"font":"Cascadia Mono","font_size":40,"line_height":1.3,"scrollback":7000,"cursor":"beam","right_click":"menu"}}"#,
        )
        .unwrap();
        let terminal = &partial.terminal;
        assert_eq!(terminal.font, "Cascadia Mono");
        assert_eq!(terminal.font_size, 24.);
        assert_eq!(terminal.line_height, 1.25);
        assert_eq!(terminal.scrollback, 5_000);
        assert_eq!(terminal.cursor, TerminalCursor::Beam);
        assert_eq!(terminal.right_click, RightClick::Menu);
        assert!(
            serde_json::to_string(&partial)
                .unwrap()
                .contains("\"terminal\":")
        );
        let empty = super::parse(r#"{"terminal":{"font":" ","font_size":2}}"#).unwrap();
        assert_eq!(empty.terminal.font, TerminalSettings::DEFAULT_FONT);
        assert_eq!(empty.terminal.font_size, 9.);
    }

    #[test]
    fn 自动获取的间隔收到最近的一档() {
        let read = |text: &str| super::parse(text).unwrap().auto_fetch_minutes;
        assert_eq!(read("{}"), 10);
        assert_eq!(read(r#"{"auto_fetch_minutes":0}"#), 0);
        assert_eq!(read(r#"{"auto_fetch_minutes":7}"#), 5);
        assert_eq!(read(r#"{"auto_fetch_minutes":999}"#), 60);
    }

    #[test]
    fn 工作区的下标越界时收回来() {
        let text = r#"{"workspaces":[{"name":"a","tabs":[],"active":5}],"active_workspace":9}"#;
        let mut settings: Settings = serde_json::from_str(text).unwrap();
        settings.normalize();
        assert_eq!(settings.active_workspace, 0);
        assert_eq!(settings.workspaces[0].active, 0);
    }

    #[test]
    fn 旧设置文件没有语言这一项时保持中文() {
        use fr_core::i18n::Language;
        // 1.1 以前存的：没有 language
        let old = super::parse(r#"{"servers":[],"repos":[]}"#).unwrap();
        assert_eq!(old.language, Language::Chinese);
        // 存过语言的照它来
        let system = super::parse(r#"{"language":"system"}"#).unwrap();
        assert_eq!(system.language, Language::System);
        let english = super::parse(r#"{"language":"en"}"#).unwrap();
        assert_eq!(english.language, Language::English);
        // 新装的（没有设置文件）跟随系统
        assert_eq!(super::Settings::default().language, Language::System);
    }

    #[test]
    fn 新装的默认深色_旧设置文件不变() {
        use super::ThemeChoice;
        assert_eq!(super::Settings::default().theme, ThemeChoice::Dark);
        // 没存过颜色模式的旧设置文件照旧跟随系统，存过的照存的来
        let old = super::parse(r#"{"servers":[],"repos":[]}"#).unwrap();
        assert_eq!(old.theme, ThemeChoice::System);
        let light = super::parse(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(light.theme, ThemeChoice::Light);
    }

    #[test]
    fn 服务器默认启动时自动连接_不连的才写进设置() {
        // 旧的设置文件里没有这一项：自动连
        let old = r#"{"servers":[{"id":"s1","name":"dev","destination":"u@h"}]}"#;
        let mut settings = super::parse(old).unwrap();
        assert!(!settings.old_servers[0].manual_connect);
        assert!(
            !serde_json::to_string(&settings)
                .unwrap()
                .contains("manual_connect")
        );
        // 去掉了「启动时自动连接」的勾：存下来，读回来还是不连
        settings.old_servers[0].manual_connect = true;
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains(r#""manual_connect":true"#));
        assert!(super::parse(&text).unwrap().old_servers[0].manual_connect);
    }

    #[test]
    fn 会话页的固定_没有就不写_终端的位置和仓库写在一层() {
        // 什么都没固定、没收起：设置文件里没有这一项，旧的设置文件也读得进来
        let text = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!text.contains("term_hub"));
        assert_eq!(super::parse(&text).unwrap().term_hub, TermHub::default());
        let slot = TermSlot {
            entry: RepoEntry {
                server: Some("s1".into()),
                path: "/data/kuai".into(),
            },
            number: 2,
        };
        let json = serde_json::to_value(&slot).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"server": "s1", "path": "/data/kuai", "number": 2})
        );
        assert_eq!(serde_json::from_value::<TermSlot>(json).unwrap(), slot);
        let mut settings = Settings::default();
        settings.term_hub.pinned_terms.push(slot.clone());
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            super::parse(&text).unwrap().term_hub.pinned_terms,
            vec![slot.clone()]
        );
        // 只拖动排过顺序也要存下来
        let mut settings = Settings::default();
        settings.term_hub.order.push(slot.clone());
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            super::parse(&text).unwrap().term_hub.order,
            vec![slot.clone()]
        );
        // 只收起了一个仓库也要存下来
        let mut settings = Settings::default();
        settings.term_hub.collapsed_repos.push(slot.entry.clone());
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            super::parse(&text).unwrap().term_hub.collapsed_repos,
            vec![slot.entry]
        );
        // 旧版存的「只看一台」和收起的工作区照样读得进来，存回去就没有了
        let old = r#"{"term_hub":{"scope":"","collapsed":[{"machine":"","name":"w"}],"collapsed_unbound":[""]}}"#;
        let text = serde_json::to_string(&super::parse(old).unwrap()).unwrap();
        assert!(!text.contains("term_hub"), "{text}");
    }

    #[test]
    fn 开着的标签页改成全局一份_只带现在用的工作区那一份() {
        let repo = |path: &str| RepoEntry {
            server: None,
            path: path.into(),
        };
        let text = r#"{
            "current": {"id": "w2"},
            "views": [
                {"id": "w1", "tabs": [{"path": "C:/a"}], "active": 1},
                {"id": "w2", "tabs": [{"path": "C:/b"}, {"path": "C:/c"}], "active": 1,
                 "closed": [{"path": "C:/d"}, {"path": "C:/b"}], "pinned": [{"path": "C:/c"}]}
            ]
        }"#;
        let settings = super::parse(text).unwrap();
        let tabs = settings.tabs();
        // 别的工作区（w1）的不带；固定的排在最前，选中的还是原来那个
        assert_eq!(tabs.repos, [repo("C:/c"), repo("C:/b")]);
        assert_eq!(tabs.front, Front::Repo(repo("C:/b")));
        assert_eq!(tabs.pinned, [repo("C:/c")]);
        // 开着的不算刚关掉的
        assert_eq!(tabs.closed, [repo("C:/d")]);
        // 迁过一次就不再动：存下来再读还是这一份
        let saved = serde_json::to_string(&settings).unwrap();
        assert_eq!(super::parse(&saved).unwrap().tabs(), tabs);
        // 原来选中的是「仓库」页（0）：现在是服务器页；什么都没开：工作区页
        let servers = text.replace("\"active\": 1,\n", "\"active\": 0,\n");
        assert_eq!(super::parse(&servers).unwrap().tabs().front, Front::Servers);
        let fresh = super::parse("{}").unwrap();
        assert_eq!(fresh.tabs(), &Tabs::default());
        assert_eq!(fresh.tabs().front, Front::Workspaces);
    }

    #[test]
    fn 标签页里服务器移除了的不留_显示着的不在了回到工作区页() {
        let entry = |server: Option<&str>, path: &str| RepoEntry {
            server: server.map(str::to_string),
            path: path.into(),
        };
        let mut settings = Settings::default();
        let gone = entry(Some("s9"), "/x");
        let relayed = entry(Some("s1>s7"), "/y");
        let tabs = settings.tabs_mut();
        tabs.repos = vec![
            entry(None, "C:/a"),
            gone.clone(),
            relayed.clone(),
            gone.clone(),
        ];
        tabs.front = Front::Repo(gone.clone());
        // 主机名单还没读到（它在本机的 kuaid 那里）：都留着，只去掉重复的
        settings.normalize();
        assert_eq!(settings.tabs().repos.len(), 3);
        assert_eq!(settings.tabs().front, Front::Repo(gone.clone()));
        // 读到了
        settings.set_servers(&[listed("s1")], true);
        let tabs = settings.tabs();
        assert_eq!(tabs.repos, [entry(None, "C:/a"), relayed]);
        assert_eq!(tabs.front, Front::Workspaces);
    }

    #[test]
    fn 旧设置里的终端标签页_读的时候不管() {
        // 1.17 显示着终端标签页时存下的样子
        let text = r#"{"tabs": {
            "repos": [{"path": "C:/a"}],
            "terms": [{"path": "C:/a", "number": 1}],
            "front": {"term": {"path": "C:/a", "number": 1}}
        }}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        let tabs = settings.tabs();
        assert_eq!(tabs.repos.len(), 1);
        assert_eq!(tabs.front, Front::Workspaces);
        // 读得懂的照常读
        let text =
            r#"{"tabs": {"repos": [{"path": "C:/a"}], "front": {"repo": {"path": "C:/a"}}}}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        assert!(matches!(settings.tabs().front, Front::Repo(_)));
        let text = r#"{"tabs": {"front": "servers"}}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        assert_eq!(settings.tabs().front, Front::Servers);
        // 文件页、远程页
        let text =
            r#"{"tabs": {"repos": [{"path": "C:/a"}], "front": {"files": {"path": "C:/a"}}}}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        assert!(matches!(settings.tabs().front, Front::Files(_)));
        let text = r#"{"tabs": {"front": "ssh"}}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        assert_eq!(settings.tabs().front, Front::Ssh);
    }
}
