//! 合并请求和检查（原型 merge-requests）：图标、状态的字、悬停的一句，哪个分支、哪个提交配哪个合并请求，
//! 读不到时画什么，「托管平台」页的一行。读和做见 [`fr_core::forge`]，这里只算给界面看的。

mod book;

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub use book::*;
use fr_core::forge::{
    self, Board, Check, Checks, Draft, Kind, Outcome, Place, Request, Review, Site, State, Trouble,
    Why,
};
use fr_core::hosting::{self, Forge};
use fr_core::i18n::{self, Lang, tr};
use fr_core::refs::{Branch, Refs};
use fr_core::repo::Remote;
use fr_core::task_text;
use fr_core::tf;

/// 远程没说默认分支时挨个找。
const DEFAULTS: [&str; 3] = ["main", "master", "develop"];
/// 自己的仓库是从它复刻来的：合并请求在它那里。
const UPSTREAM: &str = "upstream";

/// 一个远程在哪种平台上、做得了什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeSpot {
    pub remote: String,
    /// 主机名，带端口
    pub host: String,
    /// 仓库首页
    pub web: String,
    /// 仓库首页不写 `https://`：显示用
    pub shown: String,
    /// 哪种平台（[`Forge::key`]）；还没指定的是空的
    pub forge: String,
    pub name: String,
    /// 「合并请求」的叫法：句子里用的
    pub request: String,
    /// 标题里用的（英文是复数、首字母大写）
    pub heading: String,
    /// 有没有合并请求这一页：能读，或者还没指定平台、指定的插件不在
    pub page: bool,
    pub checks: bool,
    pub create: bool,
}

/// 各远程里有网页的，照远程的先后。`machine`：仓库在哪台主机上。
pub fn spots(remotes: &[(String, Remote)], machine: &str) -> Vec<ForgeSpot> {
    (remotes.iter())
        .filter_map(|(name, remote)| spot(name, remote.url.as_deref()?, machine))
        .collect()
}

pub fn spot(remote: &str, url: &str, machine: &str) -> Option<ForgeSpot> {
    let web = hosting::web(url)?;
    let known = hosting::forge_on(machine, &web.host, None);
    let forge = known.clone().unwrap_or_else(Forge::other);
    let request = forge.request().to_string();
    Some(ForgeSpot {
        remote: remote.to_string(),
        page: known.is_none()
            || forge.does("requests")
            || hosting::missing_on(machine, &web.host).is_some(),
        checks: forge.does("checks"),
        create: forge.does("create"),
        forge: known.as_ref().map_or(String::new(), Forge::key),
        name: known.as_ref().map_or("", Forge::label).to_string(),
        heading: heading(&request),
        request,
        shown: bare(&web.base),
        web: web.base,
        host: web.host,
    })
}

fn bare(web: &str) -> String {
    web.split_once("://").map_or(web, |(_, rest)| rest).into()
}

/// 标题、左栏里的写法。
fn heading(request: &str) -> String {
    let mut letters = request.chars();
    match (i18n::lang(), letters.next()) {
        (Lang::En, Some(first)) => format!("{}{}s", first.to_uppercase(), letters.as_str()),
        _ => request.to_string(),
    }
}

/// 合并请求看哪个远程的：有这一页的里面，复刻来的看 `upstream`，不然是当前分支上游所在的，再是 `origin`、第一个。
/// 都没有这一页的照样挑一个（在网页上打开用）。
pub fn home(spots: &[ForgeSpot], upstream: Option<&str>) -> Option<String> {
    let shown: Vec<&ForgeSpot> = match spots.iter().any(|spot| spot.page) {
        true => spots.iter().filter(|spot| spot.page).collect(),
        false => spots.iter().collect(),
    };
    let has = |name: &str| shown.iter().any(|spot| spot.remote == name);
    let upstream = upstream.and_then(|name| {
        (spots.iter().map(|spot| spot.remote.as_str()))
            .filter(|remote| {
                name.strip_prefix(*remote)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|remote| remote.len())
    });
    [Some(UPSTREAM), upstream, Some("origin")]
        .into_iter()
        .flatten()
        .find(|name| has(name))
        .or_else(|| shown.first().map(|spot| spot.remote.as_str()))
        .map(str::to_string)
}

// ---------- 分支推到了哪 ----------

/// 一个分支推到了哪。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Pushed {
    pub remote: String,
    /// 在远程上叫什么
    pub branch: String,
    /// 远程上的它最新的提交；远程上已经没有了是空的
    pub tip: String,
}

/// 远程分支的名字（`origin/feature/x`）拆成（远程，分支）：远程名里可以有 `/`，取最长的前缀，都不是的按第一个
/// `/` 拆。
pub fn split<'a>(name: &'a str, remotes: &[(String, Remote)]) -> Option<(&'a str, &'a str)> {
    (remotes.iter())
        .filter_map(|(remote, _)| {
            let rest = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some((&name[..remote.len()], rest))
        })
        .max_by_key(|(remote, _)| remote.len())
        .or_else(|| name.split_once('/'))
}

/// 远程的默认分支：`refs/remotes/<远程>/HEAD` 指着的；没设时按有没有 main、master、develop 猜。
pub fn default_branch(remote: &str, refs: &Refs, remotes: &[(String, Remote)]) -> Option<String> {
    let recorded = (remotes.iter())
        .find(|(name, _)| name == remote)
        .and_then(|(_, info)| info.head.clone());
    recorded.or_else(|| {
        let has = |name: &&str| {
            let full = format!("{remote}/{name}");
            refs.remotes.iter().any(|one| one.name == full)
        };
        DEFAULTS
            .iter()
            .find(|name| has(name))
            .map(|name| (*name).into())
    })
}

/// 本地分支推到了哪：同名的远程分支在前（从别的分支建出来的，上游可能还是那一个），再是上游。没推送过是 None。
pub fn pushed(branch: &Branch, refs: &Refs, remotes: &[(String, Remote)]) -> Option<Pushed> {
    let find = |remote: &str, name: &str| {
        let full = format!("{remote}/{name}");
        let tip = (refs.remotes.iter())
            .find(|one| one.name == full)?
            .target
            .clone();
        Some(Pushed {
            remote: remote.into(),
            branch: name.into(),
            tip,
        })
    };
    let upstream = (branch.upstream.as_deref()).and_then(|name| split(name, remotes));
    let first = upstream.map(|(remote, _)| remote);
    let rest = remotes.iter().map(|(name, _)| name.as_str());
    if let Some(same) = (first.into_iter().chain(rest)).find_map(|one| find(one, &branch.name)) {
        return Some(same);
    }
    let (remote, name) = upstream?;
    let own = name == branch.name;
    if !own && default_branch(remote, refs, remotes).as_deref() == Some(name) {
        return None;
    }
    Some(find(remote, name).unwrap_or_else(|| Pushed {
        remote: remote.into(),
        branch: name.into(),
        tip: String::new(),
    }))
}

/// 推到 `pushed` 的分支，在远程 `home` 的合并请求里来源写成什么：同一个仓库的是分支名，别的仓库的
/// 是 `用户:分支`、`组/仓库:分支`。不在同一个平台上的没有。
fn sources(pushed: &Pushed, home: &str, remotes: &[(String, Remote)]) -> Vec<String> {
    let web = |name: &str| {
        let (_, remote) = remotes.iter().find(|(one, _)| one == name)?;
        hosting::web(remote.url.as_deref()?)
    };
    let same = vec![pushed.branch.clone()];
    if pushed.remote == home {
        return same;
    }
    let (Some(mine), Some(home)) = (web(&pushed.remote), web(home)) else {
        return Vec::new();
    };
    if mine.host != home.host {
        return Vec::new();
    }
    if mine.path().eq_ignore_ascii_case(&home.path()) {
        return same;
    }
    [mine.owner.clone(), mine.path()]
        .map(|who| format!("{}:{}", who.to_lowercase(), pushed.branch))
        .into()
}

/// 来源的写法统一：用户名不分大小写。
fn source_key(source: &str) -> String {
    match source.split_once(':') {
        Some((who, branch)) => format!("{}:{branch}", who.to_lowercase()),
        None => source.to_string(),
    }
}

/// 哪个分支、哪个提交配哪个合并请求：值是第几个。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Marks {
    /// 本地分支
    pub branches: BTreeMap<String, usize>,
    /// 远程分支（`origin/x`）
    pub remotes: BTreeMap<String, usize>,
    /// 来源分支最新的提交
    pub commits: BTreeMap<String, usize>,
}

/// 给分支、提交配上合并请求（在远程 `home` 的仓库里）：打开着的；已经合并、关闭了的，要分支还停在那里没有新的
/// 提交才算。
pub fn marks(requests: &[Request], home: &str, refs: &Refs, remotes: &[(String, Remote)]) -> Marks {
    let mut by: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, one) in requests.iter().enumerate() {
        by.entry(source_key(&one.source)).or_default().push(at);
    }
    let pick = |pushed: &Pushed, local: &str| {
        let mine: Vec<usize> = (sources(pushed, home, remotes).iter())
            .filter_map(|source| by.get(source))
            .flatten()
            .copied()
            .collect();
        let newest = |fits: &dyn Fn(&Request) -> bool| {
            (mine.iter().copied())
                .filter(|at| fits(&requests[*at]))
                .max_by_key(|at| requests[*at].updated)
        };
        newest(&|one| one.state == State::Open).or_else(|| {
            newest(&|one| !one.head.is_empty() && [&*pushed.tip, local].contains(&&*one.head))
        })
    };
    let mut marks = Marks::default();
    for branch in &refs.branches {
        let at = pushed(branch, refs, remotes).and_then(|to| pick(&to, &branch.target));
        if let Some(at) = at {
            marks.branches.insert(branch.name.clone(), at);
        }
    }
    for branch in &refs.remotes {
        let Some((remote, name)) = split(&branch.name, remotes) else {
            continue;
        };
        let to = Pushed {
            remote: remote.into(),
            branch: name.into(),
            tip: branch.target.clone(),
        };
        if let Some(at) = pick(&to, "") {
            marks.remotes.insert(branch.name.clone(), at);
        }
    }
    for (at, one) in requests.iter().enumerate() {
        if one.head.is_empty() {
            continue;
        }
        let better = marks.commits.get(&one.head).is_none_or(|old| {
            let rank = |one: &Request| (one.state == State::Open, one.updated);
            rank(one) > rank(&requests[*old])
        });
        if better {
            marks.commits.insert(one.head.clone(), at);
        }
    }
    marks
}

/// 要另问检查的提交：远程 `home` 各分支最新的，合并请求自己带着的不问。当前分支的、默认分支的、本地也有的在前，
/// 最多 [`forge::COMMITS`] 个。
pub fn tips(
    requests: &[Request],
    home: &str,
    refs: &Refs,
    remotes: &[(String, Remote)],
) -> Vec<String> {
    let asked: BTreeSet<&str> = (requests.iter())
        .filter(|one| one.state == State::Open && one.checks != Outcome::None)
        .map(|one| one.head.as_str())
        .collect();
    let here = |current: bool| {
        (refs.branches.iter())
            .filter(move |branch| branch.current == current)
            .filter_map(|branch| pushed(branch, refs, remotes))
            .filter(|to| to.remote == home)
            .map(|to| to.tip)
    };
    let main = default_branch(home, refs, remotes).map(|name| format!("{home}/{name}"));
    let main = (refs.remotes.iter()).filter(|one| Some(&one.name) == main.as_ref());
    let all = (refs.remotes.iter())
        .filter(|one| split(&one.name, remotes).is_some_and(|(remote, _)| remote == home));
    let mut seen = BTreeSet::new();
    (here(true).chain(main.map(|one| one.target.clone())))
        .chain(here(false))
        .chain(all.map(|one| one.target.clone()))
        .filter(|id| !id.is_empty() && !asked.contains(id.as_str()) && seen.insert(id.clone()))
        .take(forge::COMMITS)
        .collect()
}

// ---------- 合并请求 ----------

/// 合并请求画哪个图标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum RequestKind {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

/// 检查画哪个图标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CheckKind {
    /// 没有检查，不画
    #[default]
    None,
    Pass,
    Fail,
    Running,
    Skipped,
}

impl From<Outcome> for CheckKind {
    fn from(one: Outcome) -> CheckKind {
        match one {
            Outcome::None => CheckKind::None,
            Outcome::Pass => CheckKind::Pass,
            Outcome::Fail => CheckKind::Fail,
            Outcome::Running => CheckKind::Running,
            Outcome::Skipped => CheckKind::Skipped,
        }
    }
}

/// 一个合并请求：列表的一行、小牌、卡片、详情都用它。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RequestLine {
    /// 带着 `!`、`#`
    pub id: String,
    pub title: String,
    pub url: String,
    pub kind: RequestKind,
    /// 「打开」「草稿」「已合并」「已关闭」
    pub state: String,
    pub source: String,
    pub target: String,
    /// 来源分支最新的提交
    pub head: String,
    pub author: String,
    /// 毫秒
    pub updated: u64,
    pub checks: CheckKind,
    /// 「通过」；没有检查是空的
    pub checked: String,
    /// 小牌上跟着画检查：打开着、有检查
    pub marked: bool,
    /// 「已批准」；没有是空的
    pub review: String,
    /// 评审的颜色：`ok`、`warn`，空的是次要文字色
    pub review_tone: String,
    /// 悬停小牌：「!128 标题 · 打开 · 检查通过」
    pub tip: String,
    /// 来源就是当前分支
    pub current: bool,
    /// 来自别的仓库
    pub fork: bool,
}

/// 悬停时检查写的一句。
fn checked(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::None => "",
        CheckKind::Pass => tr("检查通过"),
        CheckKind::Fail => tr("检查失败"),
        CheckKind::Running => tr("检查进行中"),
        CheckKind::Skipped => tr("检查未运行"),
    }
}

fn joined(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|one| !one.is_empty())
        .collect();
    parts.join(" · ")
}

/// `checks`：另外读到过的 `head` 的检查，比列表里带着的新。
pub fn line(one: &Request, checks: Option<&Checks>, current: bool) -> RequestLine {
    let checks = checks.map_or(one.checks, |checks| checks.state);
    let kind = match one.state {
        State::Open if one.draft => RequestKind::Draft,
        State::Open => RequestKind::Open,
        State::Merged => RequestKind::Merged,
        State::Closed => RequestKind::Closed,
    };
    let marked = one.state == State::Open && checks != Outcome::None;
    let named = format!("{} {}", one.id, one.title);
    let said = match marked {
        true => checked(checks.into()),
        false => "",
    };
    RequestLine {
        id: one.id.clone(),
        title: one.title.clone(),
        url: one.url.clone(),
        kind,
        state: one.label().into(),
        source: one.source.clone(),
        target: one.target.clone(),
        head: one.head.clone(),
        author: one.author.clone(),
        updated: one.updated,
        checks: checks.into(),
        checked: checks.label().into(),
        marked,
        review: one.review.label().into(),
        review_tone: match one.review {
            Review::Approved => "ok",
            Review::Changes => "warn",
            _ => "",
        }
        .into(),
        tip: joined(&[&named, one.label(), said]),
        current,
        fork: one.source.contains(':'),
    }
}

// ---------- 检查 ----------

/// 一项检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CheckLine {
    pub name: String,
    pub kind: CheckKind,
    /// 右边写的：用了多久，不知道的写状态
    pub note: String,
    pub url: String,
}

/// 一个提交的检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CheckList {
    pub kind: CheckKind,
    /// 「3/5」：通过的、要运行的；没有要运行的是空的
    pub count: String,
    /// 悬停小牌：「检查通过 · 5/5」；没有检查是空的
    pub tip: String,
    /// 失败的在前，再是进行中、通过、没运行的
    pub items: Vec<CheckLine>,
}

/// 一行里写检查的结果：「检查 3/5 通过」；不知道有几项的写「检查通过」，没有检查是空的。
pub fn checks_text(kind: CheckKind, count: &str) -> String {
    match (kind, count) {
        (CheckKind::None, _) => String::new(),
        (kind, "") => checked(kind).to_string(),
        (_, count) => tf!("检查 {count} 通过", count),
    }
}

pub fn checks(checks: &Checks) -> CheckList {
    let ran = |one: &&Check| !matches!(one.state, Outcome::Skipped | Outcome::None);
    let all = checks.items.iter().filter(ran).count();
    let good = (checks.items.iter()).filter(|one| one.state == Outcome::Pass);
    let count = match all {
        0 => String::new(),
        all => format!("{}/{all}", good.count()),
    };
    let kind = checks.state.into();
    let mut items: Vec<&Check> = checks.items.iter().collect();
    items.sort_by_key(|one| match one.state {
        Outcome::Fail => 0,
        Outcome::Running => 1,
        Outcome::Pass => 2,
        Outcome::Skipped | Outcome::None => 3,
    });
    CheckList {
        tip: match kind {
            CheckKind::None => String::new(),
            kind => joined(&[checked(kind), &count]),
        },
        kind,
        count,
        items: (items.iter())
            .map(|one| CheckLine {
                name: one.name.clone(),
                kind: match one.state {
                    Outcome::None => CheckKind::Skipped,
                    state => state.into(),
                },
                note: match one.ms {
                    0 if one.state == Outcome::None => Outcome::Skipped.label().into(),
                    0 => one.state.label().into(),
                    ms => task_text::duration((ms / 1000).max(1)),
                },
                url: one.url.clone(),
            })
            .collect(),
    }
}

// ---------- 读不到时 ----------

/// 读不到时的按钮做什么。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ForgeFix {
    /// 没有按钮
    #[default]
    None,
    /// 指定是哪种平台
    Pick,
    /// 填令牌
    Token,
    /// 去「插件」页
    Plugins,
    Retry,
}

/// 读不到时说的：有上次读到的画成上面一条，没有的居中。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeNotice {
    /// Lucide 图标的名字
    pub icon: String,
    pub title: String,
    pub text: String,
    pub fix: ForgeFix,
    pub button: String,
    pub banner: bool,
}

/// `had`：上次什么时候读到的，写好的时刻（「14:05」）；从来没读到过是空的。`now`：现在，毫秒。
pub fn notice(place: &Place, trouble: &Trouble, had: &str, now: u64) -> ForgeNotice {
    let host = place.host.as_str();
    let request = place.request.as_str();
    let (icon, title, text) = match trouble.why {
        Why::Unset => (
            "globe",
            tf!("未指定 {host} 的托管平台", host),
            tf!("指定后可查看{request}和检查。", request),
        ),
        Why::Plugin => (
            "package",
            trouble.message.clone(),
            tf!("启用后可查看{request}和检查。", request),
        ),
        Why::Token => (
            "key-round",
            tf!("需要 {host} 的令牌", host),
            trouble.message.clone(),
        ),
        Why::Expired => (
            "key-round",
            tf!("{host} 的令牌不可用", host),
            trouble.message.clone(),
        ),
        Why::Limited => (
            "hourglass",
            tf!("{host} 已限制请求", host),
            later(trouble.retry, now),
        ),
        Why::Failed => (
            "triangle-alert",
            tr("读取失败").to_string(),
            trouble.message.clone(),
        ),
        Why::Nowhere | Why::Plain => ("globe", trouble.message.clone(), String::new()),
    };
    let (fix, button) = fix(trouble.why);
    let banner = !had.is_empty();
    let had = match banner {
        true => tf!("以下为 {time} 读取的内容", time = had),
        false => String::new(),
    };
    // 一条里放不下说明：标题、按钮说得清了
    let text = match trouble.why {
        Why::Unset | Why::Plugin if banner => String::new(),
        _ => text,
    };
    ForgeNotice {
        icon: icon.into(),
        title,
        text: joined(&[&text, &had]),
        fix,
        button: button.into(),
        banner,
    }
}

/// 平台看不了合并请求的（没有这一页，照旧网址进来时说一声）。
pub fn plain(spot: &ForgeSpot) -> ForgeNotice {
    // 认得的平台：装上、启用插件就能看
    let known = spot.forge != hosting::OTHER && !spot.forge.contains('/');
    let (title, text) = match known {
        true => (
            tf!(
                "支持 {name} 的插件未安装或未启用",
                name = spot.name.as_str()
            ),
            tf!(
                "启用后可查看{request}和检查。",
                request = spot.request.as_str()
            ),
        ),
        false => (tr("此平台仅支持打开网页").to_string(), String::new()),
    };
    ForgeNotice {
        icon: "globe".into(),
        title,
        text,
        fix: match known {
            true => ForgeFix::Plugins,
            false => ForgeFix::None,
        },
        button: if known { tr("管理插件") } else { "" }.into(),
        banner: false,
    }
}

fn fix(why: Why) -> (ForgeFix, &'static str) {
    match why {
        Why::Unset => (ForgeFix::Pick, tr("指定平台…")),
        Why::Plugin => (ForgeFix::Plugins, tr("管理插件")),
        Why::Token => (ForgeFix::Token, tr("设置令牌…")),
        Why::Expired => (ForgeFix::Token, tr("更换令牌…")),
        Why::Limited => (ForgeFix::Retry, tr("立即重试")),
        Why::Failed => (ForgeFix::Retry, tr("重试")),
        Why::Nowhere | Why::Plain => (ForgeFix::None, ""),
    }
}

/// 限流的多久以后重试；不知道的不写。
fn later(retry: u64, now: u64) -> String {
    match retry.saturating_sub(now).div_ceil(60_000) {
        0 => String::new(),
        n => tf!("{n} 分钟后重试", n),
    }
}

// ---------- 创建 ----------

/// 创建合并请求的框里，两个分支下面那一行，和按钮。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DraftLook {
    /// 「3 个提交 · 4 个文件」；还不能创建的是原因
    pub text: String,
    /// 「+96」「−18」；没有的是空的
    pub added: String,
    pub removed: String,
    /// 「2 个提交待推送」；没有是空的
    pub unpushed: String,
    /// 能不能创建（标题另看）
    pub ready: bool,
    /// 先推送
    pub push: bool,
    pub button: String,
}

pub fn draft(draft: &Draft) -> DraftLook {
    let push = draft.fresh || draft.unpushed > 0;
    let button = match push {
        true => tr("推送并创建"),
        false => tr("创建"),
    };
    if let Some(problem) = &draft.problem {
        return DraftLook {
            text: problem.clone(),
            button: button.into(),
            ..DraftLook::default()
        };
    }
    let lines = |sign: &str, n: u64| match n {
        0 => String::new(),
        n => format!("{sign}{n}"),
    };
    DraftLook {
        text: joined(&[
            &tf!("{n} 个提交", n = draft.commits),
            &tf!("{n} 个文件", n = draft.files),
        ]),
        added: lines("+", draft.added),
        removed: lines("−", draft.removed),
        unpushed: match draft.unpushed {
            0 => String::new(),
            n => tf!("{n} 个提交待推送", n),
        },
        ready: true,
        push,
        button: button.into(),
    }
}

// ---------- 「托管平台」页 ----------

/// 一个主机名。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SiteLine {
    pub host: String,
    /// 平台的名字；没指定的是「—」
    pub name: String,
    /// 用到它的仓库，目录
    pub repos: Vec<String>,
    pub state: String,
    /// `warn`、`bad`、`mute`，空的是普通文字
    pub tone: String,
    /// 悬停状态看的
    pub tip: String,
    pub fix: ForgeFix,
    /// 空的是不用做什么
    pub button: String,
    /// 指定过，能删
    pub saved: bool,
}

pub fn sites(board: &Board, now: u64) -> Vec<SiteLine> {
    board
        .sites
        .iter()
        .map(|site| site_line(site, now))
        .collect()
}

fn site_line(site: &Site, now: u64) -> SiteLine {
    let (state, tone, tip) = match &site.trouble {
        // 刚存过令牌、还没试过
        None if site.checked == 0 => (tr("未检查"), "mute", String::new()),
        None => {
            let tip = match site.message.as_str() {
                "" => String::new(),
                who => tf!("已登录：{who}", who),
            };
            (tr("正常"), "", tip)
        }
        Some(trouble) => {
            let (state, tone) = match trouble.why {
                Why::Unset => (tr("未指定平台"), "warn"),
                Why::Plain => (tr("仅支持打开网页"), "mute"),
                Why::Plugin => (tr("插件未启用"), "warn"),
                Why::Token => (tr("未设置令牌"), "warn"),
                Why::Expired => (tr("令牌不可用"), "bad"),
                Why::Limited => (tr("已限制请求"), "warn"),
                Why::Failed | Why::Nowhere => (tr("连接失败"), "bad"),
            };
            let tip = match trouble.why {
                Why::Limited => later(trouble.retry, now),
                _ => trouble.message.clone(),
            };
            (state, tone, tip)
        }
    };
    let (fix, button) = match &site.trouble {
        // 重试在标题那一行
        Some(trouble) if !matches!(trouble.why, Why::Failed | Why::Limited) => fix(trouble.why),
        _ => (ForgeFix::None, ""),
    };
    SiteLine {
        host: site.host.clone(),
        name: match site.name.as_str() {
            "" => "—".into(),
            name => name.into(),
        },
        repos: site.repos.clone(),
        state: state.into(),
        tone: tone.into(),
        tip,
        fix,
        button: button.into(),
        saved: site.saved,
    }
}

/// 没指定过的主机名先选着哪种：主机名里写着平台名字的是它，再是装了插件的、自带的第一种。
pub fn guess(host: &str, kinds: &[Kind]) -> String {
    let named = |kind: &&Kind| {
        let id = kind.key.rsplit('/').next().unwrap_or_default();
        !id.is_empty() && id != hosting::OTHER && host.to_ascii_lowercase().contains(id)
    };
    (kinds.iter().find(named))
        .or_else(|| kinds.iter().find(|kind| !kind.features.is_empty()))
        .or(kinds.first())
        .map_or(String::new(), |kind| kind.key.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, target: &str, upstream: &str) -> Branch {
        Branch {
            name: name.into(),
            target: target.into(),
            current: false,
            upstream: (!upstream.is_empty()).then(|| upstream.into()),
            ahead: 0,
            behind: 0,
            gone: false,
        }
    }

    fn remotes() -> Vec<(String, Remote)> {
        let remote = |url: &str, head: Option<&str>| Remote {
            url: Some(url.into()),
            head: head.map(str::to_string),
            ..Remote::default()
        };
        vec![
            (
                "origin".into(),
                remote("git@git.example.com:Me/app.git", Some("main")),
            ),
            (
                "upstream".into(),
                remote("https://git.example.com/team/app.git", Some("main")),
            ),
            ("disk".into(), remote("/srv/app.git", None)),
        ]
    }

    fn request(id: &str, source: &str, head: &str, state: State, updated: u64) -> Request {
        Request {
            id: id.into(),
            title: "标题".into(),
            source: source.into(),
            head: head.into(),
            state,
            updated,
            ..Request::default()
        }
    }

    #[test]
    fn 分支推到了哪() {
        let refs = Refs {
            remotes: vec![
                branch("origin/main", "m", ""),
                branch("origin/topic", "t", ""),
                branch("origin/shared", "s", ""),
                branch("upstream/main", "u", ""),
            ],
            ..Refs::default()
        };
        let to = |name: &str, upstream: &str| {
            let to = pushed(&branch(name, "x", upstream), &refs, &remotes())?;
            Some((to.remote, to.branch, to.tip))
        };
        let some = |remote: &str, name: &str, tip: &str| {
            Some((remote.to_string(), name.to_string(), tip.to_string()))
        };
        assert_eq!(to("topic", ""), some("origin", "topic", "t"));
        // 从 main 建出来、推送过的：上游还是 main，照同名的
        assert_eq!(to("topic", "origin/main"), some("origin", "topic", "t"));
        assert_eq!(to("fresh", "origin/main"), None);
        assert_eq!(to("local", "origin/shared"), some("origin", "shared", "s"));
        // 远程上已经删了的
        assert_eq!(to("done", "origin/done"), some("origin", "done", ""));
        assert_eq!(to("main", "upstream/main"), some("upstream", "main", "u"));
        assert_eq!(to("none", ""), None);
    }

    #[test]
    fn 合并请求看哪个远程() {
        let spots = spots(&remotes(), "nowhere");
        assert_eq!(spots.len(), 2);
        assert_eq!(&*spots[0].shown, "git.example.com/Me/app");
        // 没指定过平台：有这一页，去指定
        assert!(spots[0].page && !spots[0].create && spots[0].forge.is_empty());
        assert_eq!(
            home(&spots, Some("origin/topic")).as_deref(),
            Some("upstream")
        );
        assert_eq!(home(&spots[..1], None).as_deref(), Some("origin"));
        assert_eq!(home(&[], None), None);
        let public = spot("upstream", "https://github.com/me/app.git", "nowhere").unwrap();
        assert!(!public.page && public.name == "GitHub" && public.request == "拉取请求");
        let said = plain(&public);
        assert_eq!(said.title, "支持 GitHub 的插件未安装或未启用");
        assert_eq!(said.fix, ForgeFix::Plugins);
        // 上游的平台看不了合并请求：看自己的。都看不了的照先后
        let mine = vec![spots[0].clone(), public.clone()];
        assert_eq!(home(&mine, None).as_deref(), Some("origin"));
        let mut plain = public.clone();
        plain.remote = "origin".into();
        let both = [plain, public];
        assert_eq!(home(&both, None).as_deref(), Some("upstream"));
    }

    #[test]
    fn 分支和提交配上合并请求() {
        let refs = Refs {
            branches: vec![
                branch("main", "m", "origin/main"),
                branch("topic", "t1", "origin/topic"),
                branch("done", "d", "origin/done"),
                branch("again", "a2", "origin/again"),
            ],
            remotes: vec![
                branch("origin/main", "m", ""),
                branch("origin/topic", "t", ""),
                branch("origin/again", "a2", ""),
                branch("upstream/release", "r", ""),
            ],
            ..Refs::default()
        };
        let requests = [
            request("!1", "topic", "x", State::Closed, 9),
            request("!2", "topic", "t", State::Open, 5),
            request("!3", "done", "d", State::Merged, 4),
            // 合并以后分支又有了新提交
            request("!4", "again", "a1", State::Merged, 4),
            request("!5", "someone:topic", "z", State::Open, 7),
        ];
        let got = marks(&requests, "origin", &refs, &remotes());
        let at = |map: &BTreeMap<String, usize>| -> Vec<(String, usize)> {
            map.iter().map(|(name, at)| (name.clone(), *at)).collect()
        };
        assert_eq!(
            at(&got.branches),
            [("done".to_string(), 2), ("topic".to_string(), 1)]
        );
        assert_eq!(at(&got.remotes), [("origin/topic".to_string(), 1)]);
        assert_eq!(got.commits.get("t"), Some(&1));
        // 看上游仓库的：来源写着是谁的
        let theirs = [
            request("#7", "me:topic", "t", State::Open, 5),
            request("#8", "topic", "q", State::Open, 6),
            request("#9", "release", "r", State::Open, 6),
        ];
        let got = marks(&theirs, "upstream", &refs, &remotes());
        assert_eq!(at(&got.branches), [("topic".to_string(), 0)]);
        assert_eq!(got.remotes.get("upstream/release"), Some(&2));
        // 合并请求带着检查的那个提交不另问；默认分支在前
        let mut asked = requests.clone();
        asked[1].checks = Outcome::Pass;
        assert_eq!(tips(&asked, "origin", &refs, &remotes()), ["m", "a2"]);
        assert_eq!(
            tips(&requests, "origin", &refs, &remotes()),
            ["m", "t", "a2"]
        );
    }

    #[test]
    fn 检查照要紧的排() {
        let one = |name: &str, state, ms| Check {
            name: name.into(),
            state,
            ms,
            ..Check::default()
        };
        let got = checks(&Checks {
            state: Outcome::Fail,
            items: vec![
                one("build", Outcome::Pass, 171_000),
                one("deploy", Outcome::Skipped, 0),
                one("lint", Outcome::Running, 0),
                one("test", Outcome::Fail, 400),
            ],
        });
        let names: Vec<&str> = got.items.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(names, ["test", "lint", "build", "deploy"]);
        let notes: Vec<&str> = got.items.iter().map(|one| one.note.as_str()).collect();
        assert_eq!(notes, ["1 秒", "进行中", "2 分 51 秒", "未运行"]);
        // 没运行的不算在内
        assert_eq!((&*got.count, &*got.tip), ("1/3", "检查失败 · 1/3"));
        assert_eq!(checks(&Checks::default()), CheckList::default());
    }

    #[test]
    fn 小牌上写的() {
        let mut one = request("!128", "topic", "t", State::Open, 1);
        one.checks = Outcome::Fail;
        one.review = Review::Changes;
        let row = line(&one, None, false);
        assert_eq!(row.tip, "!128 标题 · 打开 · 检查失败");
        assert_eq!((&*row.review, &*row.review_tone), ("要求修改", "warn"));
        // 另外读到的检查更新；合并了的不画检查
        let fresh = Checks {
            state: Outcome::Pass,
            items: Vec::new(),
        };
        one.draft = true;
        assert_eq!(
            line(&one, Some(&fresh), false).tip,
            "!128 标题 · 草稿 · 检查通过"
        );
        one.state = State::Merged;
        let row = line(&one, None, false);
        assert_eq!((row.kind, row.marked), (RequestKind::Merged, false));
        assert_eq!(row.tip, "!128 标题 · 已合并");
    }

    #[test]
    fn 读不到时说的() {
        let place = Place {
            host: "git.example.com".into(),
            name: "GitLab".into(),
            request: "合并请求".into(),
            ..Place::default()
        };
        let trouble = |why, message: &str| Trouble {
            why,
            message: message.into(),
            retry: 0,
        };
        let got = notice(&place, &trouble(Why::Token, "GitLab CLI 未登录"), "", 0);
        assert_eq!((got.fix, got.banner), (ForgeFix::Token, false));
        assert_eq!(got.title, "需要 git.example.com 的令牌");
        assert_eq!(got.text, "GitLab CLI 未登录");
        // 有上次读到的
        let got = notice(&place, &trouble(Why::Failed, "连接超时"), "14:05", 0);
        assert!(got.banner);
        assert_eq!(got.text, "连接超时 · 以下为 14:05 读取的内容");
        let got = notice(&place, &trouble(Why::Unset, "x"), "14:05", 0);
        assert_eq!(got.text, "以下为 14:05 读取的内容");
        let got = notice(&place, &trouble(Why::Expired, "已过期"), "14:05", 0);
        assert_eq!(got.title, "git.example.com 的令牌不可用");
        assert_eq!(got.text, "已过期 · 以下为 14:05 读取的内容");
        let limited = Trouble {
            retry: 700_000,
            ..trouble(Why::Limited, "x")
        };
        assert_eq!(notice(&place, &limited, "", 1_000).text, "12 分钟后重试");
        assert_eq!(notice(&place, &limited, "", 800_000).text, "");
    }

    #[test]
    fn 创建前写的() {
        let mut one = Draft {
            commits: 3,
            files: 4,
            added: 96,
            unpushed: 2,
            ..Draft::default()
        };
        let look = draft(&one);
        assert_eq!(look.text, "3 个提交 · 4 个文件");
        assert_eq!((&*look.added, &*look.removed), ("+96", ""));
        assert_eq!((look.push, &*look.button), (true, "推送并创建"));
        assert_eq!(look.unpushed, "2 个提交待推送");
        one.unpushed = 0;
        assert_eq!(draft(&one).button, "创建");
        one.problem = Some("不行".into());
        let look = draft(&one);
        assert!(!look.ready && look.text == "不行" && look.added.is_empty());
    }

    #[test]
    fn 平台页_试过的才写正常() {
        let site = |checked: u64, trouble: Option<Trouble>| Site {
            host: "git.example.com".into(),
            message: "finn".into(),
            checked,
            trouble,
            ..Site::default()
        };
        let said = |site: Site| {
            let board = Board {
                sites: vec![site],
                ..Board::default()
            };
            let line = sites(&board, 0).remove(0);
            (line.state, line.tone, line.tip)
        };
        let row = |state: &str, tone: &str, tip: &str| (state.into(), tone.into(), tip.into());
        assert_eq!(said(site(5, None)), row("正常", "", "已登录：finn"));
        // 刚存过令牌
        assert_eq!(said(site(0, None)), row("未检查", "mute", ""));
        let expired = Trouble {
            why: Why::Expired,
            message: "令牌过期".into(),
            ..Trouble::default()
        };
        let bad = row("令牌不可用", "bad", "令牌过期");
        assert_eq!(said(site(0, Some(expired))), bad);
        // 主机的钟快 10 分钟：还有 5 分钟就写 5 分钟
        let limited = Trouble {
            why: Why::Limited,
            retry: 1_900_000,
            ..Trouble::default()
        };
        let board = Board {
            sites: vec![site(5, Some(limited))],
            now: 1_600_000,
            ..Board::default()
        };
        let line = sites(&board.here(1_000_000), 1_000_000).remove(0);
        assert_eq!(line.tip, "5 分钟后重试");
    }

    #[test]
    fn 先选着哪种平台() {
        let kind = |key: &str, does: bool| Kind {
            key: key.into(),
            features: does.then(|| "requests".to_string()).into_iter().collect(),
            ..Kind::default()
        };
        let kinds = [
            kind("github", false),
            kind("gitlab/gitlab", true),
            kind("gitea", false),
            kind("other", false),
        ];
        assert_eq!(guess("Gitea.example.com:3000", &kinds), "gitea");
        assert_eq!(guess("git.example.com", &kinds), "gitlab/gitlab");
        assert_eq!(guess("another.example.com", &kinds[..1]), "github");
        assert_eq!(guess("x", &[]), "");
    }
}
