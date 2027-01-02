//! 「设置 → 记忆」、右侧栏点开的同一份：主机给的 [`Shelf`]、[`Book`] 写成界面上的字，三端共用。规则在
//! [`fr_core::memory`]。
//!
//! 记忆变了、整理有进展，主机都推一次（`store.sync` 加一），页面重读；这里不记状态。

use fr_core::agent::{EditOp, counts};
use fr_core::i18n::{tr, trc};
use fr_core::mcp::SeatState;
use fr_core::memory::{
    Book, Glimpse, Head, Host, INDEX_MOST, Item, Kind, Note, Opened, Part, PartState, Peer, Peers,
    Place, Range, Run, Save, Seat, Setup, Share, Shelf, Step, StepKind, StepState, Tidied, tied,
};
use fr_core::oneshot::{Choice, Setting};
use fr_core::program::Program;
use fr_core::task_text::duration;
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::board::SpaceView;
use crate::chat::{FileView, file_diff};
use crate::mcp::{self, McpAsk};
use crate::pick::{self, AiNow, AiSeat, PickItem};
use crate::skills::hunks;
use crate::sync::Clock;

/// 项目多过这么多个时有筛选框
const MANY: usize = 8;
/// 前后对比最多几行
const LINES: usize = 2000;

/// 12345 → 12,345。
fn num(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn joined(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

/// `n` 个的一句；没有的不写。
fn some(n: usize, text: impl FnOnce(usize) -> String) -> String {
    match n {
        0 => String::new(),
        n => text(n),
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Feedback => tr("你的要求"),
        Kind::User => tr("关于你"),
        Kind::Project => tr("项目"),
        Kind::Reference => tr("资料"),
    }
}

// ---------- 清单 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemProject {
    pub key: String,
    pub name: String,
    /// 这台主机上没有这个仓库的空着
    pub dir: String,
    /// 正在使用；没有的给「使用」
    pub on: bool,
    /// 名称下面一行：「36 条记忆 · 索引 62% · 与 dev 上的 web 共用」「已排除，内容保留」
    pub line: String,
    /// 共用的几个各在哪，一行一个，悬停时写；没有共用的是空的
    pub mates: String,
    /// 「索引已满」；没满的空着，下面几句一样
    pub full: String,
    /// 「3 个会话未整理」
    pub talks: String,
    /// 「2 条待确认」：上次整理要改的，等人采用
    pub asked: String,
    /// 上次整理没做完的原因
    pub trouble: String,
    /// 它是没成，要提醒；用户自己取消的不是
    pub warn: bool,
    /// 它停在半路：做完的几批看得到结果
    pub halted: bool,
    /// 「正在整理… 1/3」
    pub run: String,
    /// 整理改了什么，还没看过
    pub news: bool,
    /// 整理的按钮：「整理…」，上次停在半路的「继续整理…」；没有能整理的空着，不画
    pub tidy: String,
    /// 有内容能看
    pub open: bool,
}

/// 名单里的一个，画成小牌。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemName {
    pub key: String,
    pub name: String,
    /// 在哪台主机上；各台都有的空着
    pub host: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemHome {
    /// 总开关
    pub on: bool,
    /// 总开关下面一行：「已有内容保留」；空着不写
    pub note: String,
    /// 使用范围：所有项目，或者仅所选项目
    pub all: bool,
    /// 「所有项目，排除 2 个」「仅 3 个项目」
    pub range: String,
    /// 排除的，或者选着的；空着时写 `names_none`，按钮写 `names_add`
    pub names: Vec<MemName>,
    pub names_none: String,
    pub names_add: String,
    /// 有内容的几个
    pub rows: Vec<MemProject>,
    /// 「另有 5 个项目暂无记忆」；没有的空着
    pub idle: String,
    /// 项目多：给筛选框
    pub filter: bool,
    /// 正在整理某一个：别的先不能整理
    pub busy: bool,
    /// 还用不上记忆的程序
    pub pending: Vec<MemPending>,
    /// 能用的程序，一家一个开关；上面几家不在里面
    pub programs: Vec<MemProgram>,
}

/// 一家程序用不用记忆。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemProgram {
    pub id: String,
    pub name: String,
    pub logo: String,
    pub on: bool,
    /// 「未安装」「写入 ~/.gemini/config/mcp_config.json」；没有的空着
    pub note: String,
}

/// 只认自己配置文件的程序，还没同意往里写：「允许…」弹 `ask`，确认了调 `mcp.agree`，再读一遍清单。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemPending {
    /// 程序的编号
    pub id: String,
    /// 「Antigravity 尚不能使用记忆」
    pub title: String,
    /// 「需要写入 ~/.gemini/config/mcp_config.json」
    pub note: String,
    /// 同 MCP 页的那个确认框
    pub ask: McpAsk,
}

/// 没开的不提。
fn pending(shelf: &Shelf) -> Vec<MemPending> {
    if !shelf.on {
        return Vec::new();
    }
    shelf
        .pending()
        .map(|seat| MemPending {
            id: seat.id.clone(),
            title: tf!("{name} 尚不能使用记忆", name = seat.name),
            note: tf!("需要写入 {path}", path = seat.writes),
            ask: mcp::agreeing(seat, true),
        })
        .collect()
}

fn programs(shelf: &Shelf) -> Vec<MemProgram> {
    let waiting: Vec<&str> = shelf.pending().map(|seat| &*seat.id).collect();
    (shelf.seats.iter())
        .filter(|seat| seat.state != SeatState::Unsupported && !waiting.contains(&&*seat.id))
        .map(|seat| MemProgram {
            id: seat.id.clone(),
            name: Program::by_id(&seat.id)
                .map_or(&*seat.name, |one| one.name)
                .into(),
            logo: logo(Program::by_id(&seat.id)),
            on: !shelf.off.contains(&seat.id),
            note: match seat.state {
                SeatState::Absent => tr("未安装").into(),
                _ if !seat.writes.is_empty() => tf!("写入 {path}", path = seat.writes),
                _ => String::new(),
            },
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemSide {
    /// 开没开
    pub on: bool,
    /// 有几个项目在使用
    pub count: u32,
    /// 「2 个项目的索引已满」；空着的不画点
    pub need: String,
}

fn run_text(run: &Run) -> String {
    match run.all {
        0 => tr("正在整理…").into(),
        // 做完了几批写成第几批
        all => tf!("正在整理… {n}/{all}", n = (run.done + 1).min(all), all),
    }
}

/// 它在哪：「dev 上的 web」，同一台上的只写名称。
fn seat_text(seat: &Seat, mine: Option<&Seat>) -> String {
    match mine.is_some_and(|mine| mine.machine == seat.machine) {
        true => seat.name.clone(),
        false => tf!(
            "{host} 上的 {name}",
            host = seat.host.as_str(),
            name = seat.name.as_str()
        ),
    }
}

/// 在几台主机上都有：一条记忆才要写是哪台的、用于哪台。
fn across(place: &Place) -> bool {
    let mut seats = place.seats.iter();
    let first = seats.next().map(|seat| &seat.machine);
    seats.any(|seat| Some(&seat.machine) != first)
}

fn project(place: &Place, all: bool, run: Option<&Run>) -> MemProject {
    let run = run
        .filter(|run| run.key == place.key)
        .map_or(String::new(), run_text);
    let calm = run.is_empty();
    let count = some(place.count, |n| tf!("{n} 条记忆", n));
    // 哪台上都没有了的，头一个就是别处的
    let (mine, mates) = match place.seats.split_first() {
        Some((mine, mates)) if !place.dir.is_empty() => (Some(mine), mates),
        _ => (None, &place.seats[..]),
    };
    let line = match place.on {
        true => joined([
            match place.count {
                0 => tr("暂无记忆").into(),
                _ => count,
            },
            some(place.count, |_| {
                tf!("索引 {n}%", n = place.tokens * 100 / INDEX_MOST)
            }),
            match mates {
                [] => String::new(),
                [one] => tf!("与 {name} 共用", name = seat_text(one, mine)),
                list => tf!("与 {n} 个项目共用", n = list.len()),
            },
        ]),
        false if all => tr("已排除，内容保留").into(),
        false => tr("未选择，内容保留").into(),
    };
    let when = |on: bool, text: String| match place.on && calm && on {
        true => text,
        false => String::new(),
    };
    MemProject {
        key: place.key.clone(),
        name: place.name.clone(),
        dir: place.dir.clone(),
        on: place.on,
        line,
        mates: (mates.iter())
            .map(|seat| format!("{} · {}", seat_text(seat, mine), seat.dir))
            .collect::<Vec<_>>()
            .join("\n"),
        full: when(place.left > 0, tr("索引已满").into()),
        talks: when(place.talks > 0, tf!("{n} 个会话未整理", n = place.talks)),
        asked: when(place.asked > 0, tf!("{n} 条待确认", n = place.asked)),
        trouble: when(true, place.trouble.clone()),
        warn: !place.cancelled,
        halted: place.on && calm && place.halted,
        news: place.on && calm && place.news > 0 && !place.halted,
        tidy: when(
            place.count > 0 || heard(place) > 0,
            match place.halted {
                true => tr("继续整理…").into(),
                false => tidy_label().into(),
            },
        ),
        open: place.on || place.count + place.archived > 0,
        run,
    }
}

/// 现在能整理到的会话：离线的主机上的看不到。
fn heard(place: &Place) -> usize {
    match place.seats.is_empty() {
        true => place.talks,
        false => (place.seats.iter())
            .filter(|seat| seat.live)
            .map(|seat| seat.talks)
            .sum(),
    }
}

/// 名单说的是不是它：共用着的算一个。
fn listed(list: &[String], place: &Place) -> bool {
    (list.iter()).any(|id| *id == place.key || place.also.contains(id))
}

fn list_of(shelf: &Shelf) -> &[String] {
    match shelf.range {
        Range::All => &shelf.skip,
        Range::Picked => &shelf.picked,
    }
}

/// 使用范围的名单能选的：各台的全部项目（读 `memory.list` 时 `on` 给 [`fr_core::memory::EVERY`]），右边写有几条。按主机分；只有
/// 一台时按工作区分（`spaces`：目录在哪几个工作区）。
pub fn choices(shelf: &Shelf, spaces: impl Fn(&str) -> Vec<String>) -> Vec<PickItem> {
    let many = !hosts(shelf).is_empty();
    (shelf.projects.iter())
        .map(|place| PickItem {
            id: place.key.clone(),
            name: place.name.clone(),
            note: match place.count {
                0 => some(place.own, |n| tf!("Claude Code 已有 {n} 条", n)),
                n => tf!("{n} 条记忆", n),
            },
            groups: match many {
                true => (place.seats.iter())
                    .map(|seat| seat.machine.clone())
                    .collect(),
                false => spaces(&place.dir),
            },
            ..PickItem::default()
        })
        .collect()
}

/// [`choices`] 按主机分时的各组：机器标识、名称；只有一台时是空的。
pub fn hosts(shelf: &Shelf) -> Vec<(String, String)> {
    match shelf.hosts.len() {
        0 | 1 => Vec::new(),
        _ => (shelf.hosts.iter())
            .map(|host| (host.machine.clone(), host.name.clone()))
            .collect(),
    }
}

/// 名单里的，照 [`choices`] 的编号说。
pub fn chosen(shelf: &Shelf) -> Vec<String> {
    let list = list_of(shelf);
    (shelf.projects.iter())
        .filter(|place| listed(list, place))
        .map(|place| place.key.clone())
        .collect()
}

/// `query` 是筛选框里写的。
pub fn home(shelf: &Shelf, query: &str) -> MemHome {
    let words = query.trim().to_lowercase();
    let run = shelf.run.as_ref();
    let hit = |place: &&Place| {
        words.is_empty()
            || place.name.to_lowercase().contains(&words)
            || place.dir.to_lowercase().contains(&words)
    };
    let all = shelf.range == Range::All;
    let filled = |place: &&Place| place.count + place.archived > 0;
    let rows = || shelf.projects.iter().filter(filled);
    let idle = (shelf.projects.iter())
        .filter(|place| place.on && !filled(place))
        .count();
    let names: Vec<MemName> = (shelf.named.iter())
        .map(|one| MemName {
            key: one.key.clone(),
            name: one.name.clone(),
            host: one.hosts.join(tr("、")),
        })
        .collect();
    MemHome {
        on: shelf.on,
        note: match !shelf.on && rows().next().is_some() {
            true => tr("已有内容保留").into(),
            false => String::new(),
        },
        all,
        range: match (all, names.len()) {
            (true, 0) => tr("所有项目").into(),
            (true, n) => tf!("所有项目，排除 {n} 个", n),
            (false, n) => tf!("仅 {n} 个项目", n),
        },
        names,
        names_none: match all {
            true => tr("没有排除的项目").into(),
            false => tr("未选择项目").into(),
        },
        names_add: match all {
            true => tr("排除项目…").into(),
            false => tr("选择项目…").into(),
        },
        rows: (rows().filter(hit))
            .map(|place| project(place, all, run))
            .collect(),
        idle: some(idle, |n| tf!("另有 {n} 个项目暂无记忆", n)),
        filter: rows().count() > MANY,
        busy: run.is_some(),
        pending: pending(shelf),
        programs: programs(shelf),
    }
}

pub fn side(shelf: &Shelf) -> MemSide {
    let on = || shelf.projects.iter().filter(|place| place.on);
    MemSide {
        on: shelf.on,
        count: on().count() as u32,
        need: some(on().filter(|place| place.left > 0).count(), |n| {
            tf!("{n} 个项目的索引已满", n)
        }),
    }
}

// ---------- 自动整理 ----------

/// 一个能选的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemPick {
    pub value: u32,
    pub label: String,
    pub on: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemSetup {
    pub auto: bool,
    pub every: String,
    pub everys: Vec<MemPick>,
    pub floor: String,
    pub floors: Vec<MemPick>,
    /// 「沿用一次性问答 · Claude Code · haiku」「Codex · gpt-5」
    pub model: String,
    /// 上面的头一种，给选的时候列在最前
    pub follow: String,
    /// 正沿用着
    pub follows: bool,
    /// 「思考较深，每批可能需要几分钟。」；想得不深的空着
    pub slow: String,
    /// 选模型的部件（[`crate::pick`]）列的、选着的：沿用着时照沿用的那个写
    pub seats: Vec<AiSeat>,
    pub now: AiNow,
}

fn every_text(hours: u32) -> String {
    match hours {
        24 => tr("每天").into(),
        168 => tr("每周").into(),
        hours if hours % 24 == 0 => tf!("每 {n} 天", n = hours / 24),
        hours => tf!("每 {n} 小时", n = hours),
    }
}

fn floor_text(percent: u32) -> String {
    match percent {
        0 => tr("不检查").into(),
        percent => format!("{percent}%"),
    }
}

/// 几个常用的；存着别的数（命令行设的）也列上。
fn picks(usual: &[u32], now: u32, text: fn(u32) -> String) -> Vec<MemPick> {
    let mut all = usual.to_vec();
    if !all.contains(&now) {
        all.push(now);
        all.sort_unstable();
    }
    (all.into_iter())
        .map(|value| MemPick {
            value,
            label: text(value),
            on: value == now,
        })
        .collect()
}

/// `setting` 是 `oneshot.get` 回的，还没读到是 None。
pub fn setup(setup: &Setup, setting: Option<&Setting>) -> MemSetup {
    let usual = setting.and_then(|setting| setting.using.as_ref());
    let follow = match (setting, usual) {
        (Some(_), None) => tr("没有可用的程序").to_string(),
        (_, usual) => joined([
            tr("沿用一次性问答").into(),
            usual.map_or(String::new(), |usual| pick::choice_text(setting, usual)),
        ]),
    };
    MemSetup {
        auto: setup.auto,
        every: every_text(setup.every),
        everys: picks(&[6, 24, 72, 168], setup.every, every_text),
        floor: floor_text(setup.floor.into()),
        floors: picks(&[0, 20, 30, 50], setup.floor.into(), floor_text),
        model: match &setup.model {
            Some(choice) => pick::choice_text(setting, choice),
            None => follow.clone(),
        },
        follow,
        follows: setup.model.is_none(),
        slow: match (setup.model.as_ref().or(usual)).map_or("", |choice| &*choice.effort) {
            "xhigh" | "max" | "ultra" => tr("思考较深，每批可能需要几分钟。").into(),
            _ => String::new(),
        },
        seats: setting.map_or(Vec::new(), |setting| pick::oneshot_seats(setting, |_| None)),
        now: setting.map_or(AiNow::default(), |setting| {
            pick::oneshot_now(setting, setup.model.as_ref().or(usual))
        }),
    }
}

/// 「使用的模型」下面那句；有的主机上没有这个程序，接着写哪几台可用。没报过的主机不说。
pub fn model_note(shelf: &Shelf, setting: Option<&Setting>) -> String {
    let usual = setting.and_then(|setting| setting.using.as_ref());
    let only = (shelf.setup.model.as_ref().or(usual)).map_or(String::new(), |choice| {
        let told = (shelf.hosts.iter())
            .filter_map(|host| Some((&*host.name, host.can.as_ref()?.contains(&choice.program))));
        let (good, bad): (Vec<_>, Vec<_>) = told.partition(|(_, can)| *can);
        if good.is_empty() || bad.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = good.into_iter().map(|(name, _)| name).collect();
        tf!("仅 {hosts} 可用", hosts = names.join(tr("、")))
    });
    joined([tr("手动整理也使用此模型").into(), only])
}

/// 改了一样以后的设置。空着的不改。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemSet {
    pub auto: Option<bool>,
    pub every: Option<u32>,
    pub floor: Option<u32>,
    /// 改用的程序；空的是沿用一次性问答
    pub program: Option<String>,
    /// 哪个预设（[`AiSeat::id`]）
    pub seat: String,
    pub model: String,
    pub effort: String,
    pub tier: String,
}

pub fn set(setup: &Setup, change: &MemSet) -> Setup {
    Setup {
        auto: change.auto.unwrap_or(setup.auto),
        every: change.every.unwrap_or(setup.every),
        floor: change
            .floor
            .map_or(setup.floor, |floor| floor.min(95) as u8),
        model: match change.program.as_deref() {
            None => setup.model.clone(),
            Some("") => None,
            Some(program) => Some(Choice {
                program: program.into(),
                preset: pick::preset_of(&change.seat).into(),
                model: change.model.clone(),
                effort: change.effort.clone(),
                tier: change.tier.clone(),
            }),
        },
    }
}

// ---------- 一个项目 ----------

/// 一条能用于哪台：机器标识（各台都用的是空的）、「仅 dev」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemFor {
    pub machine: String,
    pub label: String,
}

/// 哪台主机的哪个目录在用这一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemSeat {
    pub host: String,
    pub dir: String,
    /// 现在连得上
    pub live: bool,
}

/// 谁写的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemBy {
    /// 「手动添加」「整理时添加」「Codex」
    pub text: String,
    /// 程序的图标；不是程序写的空着
    pub logo: String,
}

fn logo(program: Option<Program>) -> String {
    let logo = program.map(|program| program.logo.unwrap_or("bot"));
    logo.unwrap_or_default().into()
}

fn by(code: &str) -> MemBy {
    let program = Program::by_id(code);
    MemBy {
        text: match (code, program) {
            ("you", _) => tr("手动添加").into(),
            ("tidy", _) => tr("整理时添加").into(),
            (_, Some(program)) => program.name.into(),
            (code, None) => code.into(),
        },
        logo: logo(program),
    }
}

/// 列表里的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemItem {
    pub name: String,
    /// 说明，一句话
    pub about: String,
    pub by: MemBy,
    pub when: String,
    /// 「内容冲突」「有其他版本」「未放入索引」「仅列名称」；搜出来的归档了的是「已归档」
    pub mark: String,
    pub warn: bool,
    pub pinned: bool,
    pub archived: bool,
    /// 只用于哪台（机器标识）；各台都用的空着
    pub only: String,
    /// 哪台主机上写的；项目只在一台上时不写，空着
    pub host: String,
    /// 同步的账上它叫什么（问「别的主机跟不跟着删」用）；不同步的空着
    pub sync: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemGroup {
    /// 「已置顶」「你的要求」；搜出来的不分组，空着
    pub title: String,
    pub items: Vec<MemItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemBook {
    pub project: MemProject,
    /// 「36 条记忆 · 索引 1,860/3,000 token」，写不下说明的另有「12 条仅列名称」
    pub note: String,
    /// 「上次整理：12-29 22:10」；没整理过的空着
    pub last: String,
    /// 「索引已满，有 2 条未放入…」；没满、正在整理的空着
    pub full: String,
    /// 「2 个文件疑似含有密钥，未共用」；没有的空着
    pub held: String,
    /// 「notes.md：第 3 行」
    pub holds: Vec<String>,
    /// 「导入 Claude Code 新增的 2 条」；没有的空着
    pub fresh: String,
    /// 两个标签：「使用中」几条、「已归档」几条
    pub live: u32,
    pub kept: u32,
    pub lives: Vec<MemGroup>,
    pub keeps: Vec<MemGroup>,
    /// 能新建、修改、置顶、归档：开着的才行
    pub edit: bool,
    /// 整理过：看得到上次的结果
    pub tidied: bool,
    /// 正在整理某个项目：先不能再整理
    pub busy: bool,
    /// 各条所在的目录，在文件页中打开用
    pub files: String,
    /// 不止一处在用：各在哪，看的那台在前；只有一处的是空的
    pub seats: Vec<MemSeat>,
    /// 「适用主机」能选的，头一个是所有主机；项目只在一台上的是空的
    pub fors: Vec<MemFor>,
}

fn only_text(host: &str) -> String {
    tf!("仅 {name}", name = host)
}

fn item(item: &Item, across: bool, searching: bool, clock: Clock) -> MemItem {
    let mark = match () {
        _ if item.clash => tr("内容冲突").into(),
        _ if item.others > 0 => tr("有其他版本").into(),
        _ if searching && item.archived => tr("已归档").into(),
        _ if item.out => tr("未放入索引").into(),
        _ if !item.only.is_empty() && across => only_text(&item.only_name),
        _ if item.named => tr("仅列名称").into(),
        _ => String::new(),
    };
    MemItem {
        name: item.name.clone(),
        about: item.about.clone(),
        by: by(&item.by),
        when: clock.when(item.at * 1000),
        mark,
        warn: item.clash || item.others > 0,
        pinned: item.pinned,
        archived: item.archived,
        only: item.only.clone(),
        host: match across {
            true => item.host.clone(),
            false => String::new(),
        },
        sync: item.sync.clone(),
    }
}

/// 主机排好了：置顶的在前，再一类一类。
fn groups(book: &Book, archived: bool, clock: Clock) -> Vec<MemGroup> {
    let across = split(book);
    let mut made: Vec<MemGroup> = Vec::new();
    for one in (book.items.iter()).filter(|one| one.archived == archived) {
        let title = match one.pinned {
            true => tr("已置顶"),
            false => kind_label(one.kind),
        };
        match made.iter_mut().find(|group| group.title == title) {
            Some(group) => group.items.push(item(one, across, false, clock)),
            None => made.push(MemGroup {
                title: title.into(),
                items: vec![item(one, across, false, clock)],
            }),
        }
    }
    made
}

/// 各条写不写是哪台的：在几台主机上，或者有只用于一台的（别的主机后来去掉了它）。
fn split(book: &Book) -> bool {
    across(&book.place) || book.items.iter().any(|one| !one.only.is_empty())
}

/// 一条能选的适用主机：有这个项目的几台，连已经选着的。
fn fors(book: &Book) -> Vec<MemFor> {
    if !split(book) {
        return Vec::new();
    }
    let mut made = vec![MemFor {
        machine: String::new(),
        label: tr("所有主机").into(),
    }];
    let seats = (book.place.seats.iter()).map(|seat| (&seat.machine, &seat.host));
    let items = (book.items.iter()).map(|one| (&one.only, &one.only_name));
    for (machine, host) in seats.chain(items) {
        if !made.iter().any(|one| one.machine == *machine) {
            made.push(MemFor {
                machine: machine.clone(),
                label: only_text(host),
            });
        }
    }
    made
}

/// 索引用了多少。
fn index_text(place: &Place) -> String {
    tf!(
        "索引 {now}/{most} token",
        now = num(place.tokens),
        most = num(INDEX_MOST)
    )
}

pub fn book(book: &Book, clock: Clock) -> MemBook {
    let place = &book.place;
    let project = project(place, book.range == Range::All, book.run.as_ref());
    MemBook {
        note: joined([
            tf!("{n} 条记忆", n = place.count),
            index_text(place),
            some(place.named, |n| tf!("{n} 条仅列名称", n)),
        ]),
        last: match place.tidied {
            0 => String::new(),
            at => tf!("上次整理：{time}", time = clock.when(at * 1000)),
        },
        full: match project.full.is_empty() {
            true => String::new(),
            false => tf!("索引已满，{n} 条未放入，会话开始时不加载。", n = place.left),
        },
        held: some(book.held.len(), |n| {
            tf!("{n} 个文件疑似含有密钥，未共用", n)
        }),
        holds: (book.held.iter())
            .map(|(file, n)| tf!("{file}：第 {n} 行", file, n))
            .collect(),
        fresh: match place.on {
            true => some(place.fresh, |n| tf!("导入 Claude Code 新增的 {n} 条", n)),
            false => String::new(),
        },
        live: place.count as u32,
        kept: place.archived as u32,
        lives: groups(book, false, clock),
        keeps: groups(book, true, clock),
        edit: place.on,
        tidied: place.tidied > 0,
        busy: book.run.is_some(),
        files: book.files.clone(),
        seats: match place.seats.len() > 1 {
            true => (place.seats.iter())
                .map(|seat| MemSeat {
                    host: seat.host.clone(),
                    dir: seat.dir.clone(),
                    live: seat.live,
                })
                .collect(),
            false => Vec::new(),
        },
        fors: fors(book),
        project,
    }
}

/// 搜出来的：连归档的一起，最像的在前。
pub fn found(book: &Book, clock: Clock) -> Vec<MemItem> {
    let across = split(book);
    (book.items.iter())
        .map(|one| item(one, across, true, clock))
        .collect()
}

/// 右侧栏「记忆」那一行的右边。
pub fn seat(book: &Book) -> String {
    match (book.main, book.place.on) {
        (_, true) => book.place.count.to_string(),
        (false, _) => tr("未开启").into(),
        (true, false) => tr("未在此项目中使用").into(),
    }
}

// ---------- 一条 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemNote {
    pub name: String,
    pub about: String,
    /// 「项目」，和它的编号
    pub kind: String,
    pub code: String,
    pub by: MemBy,
    pub when: String,
    /// `release-first.md`
    pub file: String,
    /// 用户的原话；没有的空着
    pub quote: String,
    pub text: String,
    /// 照着哪一版改的，保存时带回去
    pub rev: String,
    /// 「包含 dev 上的路径或地址…」，旁边的按钮「改为仅 dev」，按了换成只用于哪台；不用提的三个都空着
    pub tied: String,
    pub tie: String,
    pub tie_to: String,
    /// 「dev 上的修改已被较新版本取代」；没有的空着
    pub replaced: String,
    /// 被取代的几份，新的在前
    pub others: Vec<MemOther>,
}

/// 被别的主机较新的取代的一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemOther {
    pub id: String,
    /// 「被取代的版本 · 12-30 22:10 · Codex · dev」
    pub title: String,
    pub about: String,
    pub quote: String,
    pub text: String,
}

/// `book` 是它所在的项目；没给的不提路径、地址的事。
pub fn note(opened: &Opened, book: Option<&Book>, clock: Clock) -> MemNote {
    let note = &opened.note;
    let seats = book.filter(|book| across(&book.place));
    let seats = seats.map_or(&[][..], |book| &book.place.seats);
    let writer = (seats.iter())
        .find(|seat| seat.machine == note.host)
        .filter(|_| note.only.is_empty() && tied(&note.text));
    let host = writer.map_or(String::new(), |seat| seat.host.clone());
    let told = |text: String| match writer {
        Some(_) => text,
        None => String::new(),
    };
    let from = opened.others.first().map_or("", |other| &other.writer);
    MemNote {
        name: note.name.clone(),
        about: note.about.clone(),
        kind: kind_label(note.kind).into(),
        code: note.kind.code().into(),
        by: by(&note.by),
        when: clock.when(note.at * 1000),
        file: format!("{}.md", note.name),
        quote: note.quote.clone(),
        text: note.text.clone(),
        rev: note.rev(),
        tied: told(tf!(
            "包含 {host} 上的路径或地址，在其他主机上读取时附带说明",
            host = host.as_str()
        )),
        tie: told(tf!("改为仅 {host}", host = host.as_str())),
        tie_to: writer.map_or(String::new(), |seat| seat.machine.clone()),
        replaced: match (opened.others.is_empty(), from) {
            (true, _) => String::new(),
            (_, "") => tr("有修改已被较新版本取代").into(),
            (_, host) => tf!("{host} 上的修改已被较新版本取代", host),
        },
        others: (opened.others.iter())
            .map(|other| MemOther {
                id: other.id.clone(),
                title: joined([
                    tr("被取代的版本").to_string(),
                    clock.when(other.note.at * 1000),
                    by(&other.note.by).text,
                    other.writer.clone(),
                ]),
                about: other.note.about.clone(),
                quote: other.note.quote.clone(),
                text: other.note.text.clone(),
            })
            .collect(),
    }
}

/// 分类里能选的：编号、名称。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemKind {
    pub code: String,
    pub label: String,
}

pub fn kinds() -> Vec<MemKind> {
    [Kind::Feedback, Kind::User, Kind::Project, Kind::Reference]
        .map(|kind| MemKind {
            code: kind.code().into(),
            label: kind_label(kind).into(),
        })
        .into()
}

/// 新建、编辑的表单里写着的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemDraft {
    /// 新建的两个都空着
    pub name: String,
    pub rev: String,
    pub about: String,
    /// 分类的编号
    pub code: String,
    pub text: String,
}

/// 说明、内容都写了才能保存。
pub fn ready(draft: &MemDraft) -> bool {
    !draft.about.trim().is_empty() && !draft.text.trim().is_empty()
}

/// 存到项目 `key`。
pub fn save(key: &str, draft: &MemDraft) -> Save {
    Save {
        key: key.into(),
        name: draft.name.clone(),
        rev: draft.rev.clone(),
        about: draft.about.trim().into(),
        kind: Kind::read(&draft.code),
        text: draft.text.clone(),
        ..Save::default()
    }
}

/// 确认框。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemAsk {
    pub title: String,
    pub body: String,
    pub action: String,
}

/// 删除。`also` 是别的主机跟着删的那一句（[`crate::sync::also_gone`]），只在这台的是空的。
pub fn removal(about: &str, also: &str) -> MemAsk {
    let body = tf!("将删除「{name}」，此操作无法撤销。", name = about);
    MemAsk {
        title: tr("删除记忆？").into(),
        body: fr_core::i18n::sentences([body.as_str(), also]),
        action: tr("删除").into(),
    }
}

// ---------- 开启、关闭 ----------

/// 一种办法、一个范围：带着后果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemWay {
    pub code: String,
    pub title: String,
    pub note: String,
}

fn way(code: &str, title: &str, note: impl Into<String>) -> MemWay {
    MemWay {
        code: code.into(),
        title: title.into(),
        note: note.into(),
    }
}

/// 开总开关的对话框。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemOn {
    pub title: String,
    pub lead: String,
    /// 使用范围：头一个是默认的。编号 `all`、`picked`，后一种接着选项目
    pub ranges: Vec<MemWay>,
    /// 「导入 Claude Code 已有的记忆：3 个项目，共 12 条」，默认勾着；没有的空着，不画
    pub import: String,
    /// 勾着、没勾时下面的一行
    pub import_on: String,
    pub import_off: String,
    pub action: String,
}

/// 几台主机上已有的：「dev 103 条、nas 60 条（上线后导入）」。
fn import_hosts(shelf: &Shelf) -> String {
    let told = |host: &Host| match host.live {
        true => tf!("{host} {n} 条", host = host.name.as_str(), n = host.own),
        false => tf!(
            "{host} {n} 条（上线后导入）",
            host = host.name.as_str(),
            n = host.own
        ),
    };
    let list: Vec<String> = (shelf.hosts.iter())
        .filter(|host| host.own > 0)
        .map(told)
        .collect();
    some(list.len(), |_| {
        tf!(
            "导入 Claude Code 已有的记忆：{list}",
            list = list.join(tr("、"))
        )
    })
}

pub fn turning_on(shelf: &Shelf) -> MemOn {
    let found: Vec<&Place> = (shelf.projects.iter())
        .filter(|place| place.own > 0 && place.count + place.archived == 0)
        .collect();
    let import = match hosts(shelf).is_empty() {
        false => import_hosts(shelf),
        true => some(found.len(), |projects| {
            tf!(
                "导入 Claude Code 已有的记忆：{projects} 个项目，共 {n} 条",
                projects,
                n = found.iter().map(|place| place.own).sum::<usize>()
            )
        }),
    };
    MemOn {
        title: tr("使用记忆？").into(),
        lead: tr("由 Kuai 启动的会话中，各程序在同一项目内共用要求、决定和原因。").into(),
        ranges: vec![
            way("all", tr("所有项目"), tr("包括以后添加的项目，可逐个排除")),
            way("picked", tr("仅所选项目"), tr("下一步选择项目")),
        ],
        import_on: match import.is_empty() {
            true => String::new(),
            false => tr("原文件保留。索引放不下的先归档，可稍后整理。").into(),
        },
        import_off: match import.is_empty() {
            true => String::new(),
            false => tr("Claude Code 将不再读取原有的记忆。").into(),
        },
        import,
        action: tr("开启").into(),
    }
}

pub fn turning_off() -> MemAsk {
    MemAsk {
        title: tr("关闭记忆？").into(),
        body: tr("所有项目中，各程序将不再读取和写入。已有内容保留，重新开启后继续使用。").into(),
        action: tr("关闭").into(),
    }
}

// ---------- 和别的项目共用 ----------

/// 「与其他项目共用…」：几台主机上的项目，按主机分组。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemPeers {
    /// 「与 web 共用记忆」
    pub title: String,
    pub items: Vec<PickItem>,
    /// 上面的一排：主机
    pub groups: Vec<SpaceView>,
    /// 现在共用着的
    pub on: Vec<String>,
}

/// 一个项目的编号：机器标识、目录。
fn peer_id(machine: &str, dir: &str) -> String {
    format!("{machine}/{dir}")
}

pub fn peers(all: &Peers) -> MemPeers {
    let items: Vec<PickItem> = (all.list.iter())
        .map(|peer| PickItem {
            id: peer_id(&peer.machine, &peer.dir),
            name: peer.name.clone(),
            note: joined([
                peer.dir.clone(),
                match peer.sure {
                    true => tr("同一仓库").into(),
                    false => String::new(),
                },
            ]),
            groups: vec![peer.machine.clone()],
            ..PickItem::default()
        })
        .collect();
    let mut hosts: Vec<(String, String)> = Vec::new();
    for peer in &all.list {
        if !hosts.iter().any(|(machine, _)| *machine == peer.machine) {
            hosts.push((peer.machine.clone(), peer.host.clone()));
        }
    }
    MemPeers {
        title: tf!("与 {name} 共用记忆", name = all.name),
        groups: pick::groups(&hosts, &items),
        on: (all.list.iter())
            .filter(|peer| peer.on)
            .map(|peer| peer_id(&peer.machine, &peer.dir))
            .collect(),
        items,
    }
}

/// 选成 `on` 以后会怎样，写在下面。
pub fn sharing(all: &Peers, on: &[String]) -> String {
    let is = |peer: &&Peer| on.contains(&peer_id(&peer.machine, &peer.dir));
    let more = (all.list.iter().filter(is)).filter(|peer| !peer.on).count();
    let less = (all.list.iter())
        .filter(|peer| peer.on && !is(peer))
        .count();
    if more + less == 0 {
        return tr("不论名称和位置，所选项目与此项目共用一份记忆。").into();
    }
    let more = some(more, |n| {
        tf!("与所选的 {n} 个项目合并，在各主机间同步。", n)
    });
    let less = some(less, |n| {
        tf!("取消与 {n} 个项目共用，各自写入的记忆归各自的项目。", n)
    });
    fr_core::i18n::sentences([more.as_str(), less.as_str()])
}

/// 选好的，交给 `memory.share`。
pub fn share(all: &Peers, on: &[String]) -> Share {
    let list = (all.list.iter()).filter(|peer| on.contains(&peer_id(&peer.machine, &peer.dir)));
    Share {
        key: all.place.clone(),
        with: list
            .map(|peer| (peer.machine.clone(), peer.dir.clone()))
            .collect(),
        ..Share::default()
    }
}

// ---------- 整理 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemTidy {
    pub title: String,
    /// 「读取 18 个未整理的会话 · 精简现有的 64 条记忆」；有得选的写在各个选项里，空着
    pub lead: String,
    /// 从会话里点开的才有得选，头一个是默认的；空着就是 `new`。编号：`session` 此会话、`new` 整个项目
    pub scopes: Vec<MemWay>,
}

/// `session`：从哪个会话里点开的（标题）；不是的空着。
pub fn tidying(place: &Place, session: Option<&str>) -> MemTidy {
    let told = |seat: &Seat| match seat.live {
        true => tf!("{host} {n} 个", host = seat.host.as_str(), n = seat.talks),
        false => tf!(
            "{host} {n} 个（离线，未包含）",
            host = seat.host.as_str(),
            n = seat.talks
        ),
    };
    let heard = heard(place);
    let hosts = || {
        let seats = place.seats.iter().filter(|seat| seat.talks > 0);
        seats.map(told).collect::<Vec<_>>().join(tr("、"))
    };
    let talks = some(heard, |n| match (across(place), place.tidied) {
        (false, 0) => tf!("读取最近 30 天的 {n} 个会话", n),
        (false, _) => tf!("读取 {n} 个未整理的会话", n),
        (true, 0) => tf!("读取最近 30 天的会话（{hosts}）", hosts = hosts()),
        (true, _) => tf!("读取未整理的会话（{hosts}）", hosts = hosts()),
    });
    let notes = some(place.count, |n| tf!("精简现有的 {n} 条记忆", n));
    let lead = joined([talks, notes]);
    let title = tf!("整理 {name} 的记忆", name = place.name);
    match session {
        None => MemTidy {
            title,
            lead,
            ..MemTidy::default()
        },
        Some(session) => MemTidy {
            title,
            scopes: vec![
                way("session", tr("此会话"), session),
                way("new", tr("整个项目"), lead),
            ],
            ..MemTidy::default()
        },
    }
}

/// 正在做的一次整理：记忆页上的一条、「查看进度」的对话框。用了多久照现在算，界面每秒重算一次。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemRun {
    /// 什么时候开始的（Unix 秒），做完了交给 [`tidied`]
    pub since: u64,
    /// 「正在整理… 2/5 · 正在写第 2 处 · 1:53」
    pub line: String,
    /// 它的后半句；还没开始问的空着
    pub now: String,
    /// 「正在整理 web」
    pub title: String,
    /// 「Claude Code · opus · 最高 · 已用 3 分 20 秒」
    pub about: String,
    pub parts: Vec<MemPart>,
}

/// 整理的一批。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemPart {
    /// 「代理的范围、提交说明的长度」「45 条记忆」
    pub name: String,
    /// 「等待中」「正在思考 · 1:32」「正在写第 2 处 · 1:53」「3 处改动 · 1 分 54 秒」
    pub said: String,
    /// `wait` 还没轮到、`run` 在做、`done` 做完了
    pub state: String,
    pub talks: Vec<MemTalk>,
    /// 写出来的改动，做完的是存进去的
    pub ops: Vec<MemOp>,
    /// 在做、还没有改动：「还没有写出改动」
    pub none: String,
}

/// 看的一个会话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemTalk {
    pub title: String,
    /// 「12 轮 · dev」
    pub note: String,
}

/// 一处改动的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemOp {
    pub tag: String,
    pub about: String,
}

fn tag(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Add => tr("新增"),
        StepKind::Edit => trc("记忆", "修改"),
        StepKind::Archive => trc("记忆", "归档"),
        StepKind::Only => tr("限定"),
    }
}

/// 从 `since`（Unix 秒）到现在几秒；两台的钟差一点的，不写成负的。
fn spent(since: u64, clock: Clock) -> u64 {
    (clock.now / 1000).saturating_sub(since)
}

/// 「1:53」：一秒一跳的。
fn ticking(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn talk_title(head: &Head) -> String {
    match head.title.trim() {
        "" => tr("未命名的对话").into(),
        title => title.into(),
    }
}

fn part(part: &Part, clock: Clock) -> MemPart {
    let now = || ticking(spent(part.since, clock));
    let said = match part.state {
        PartState::Waiting => tr("等待中").into(),
        PartState::Thinking => joined([tr("正在思考").into(), now()]),
        PartState::Writing => joined([tf!("正在写第 {n} 处", n = part.ops.len() + 1), now()]),
        PartState::Done => joined([
            match part.ops.len() {
                0 => tr("没有改动").into(),
                n => tf!("{n} 处改动", n),
            },
            duration(part.spent),
        ]),
    };
    let state = match part.state {
        PartState::Waiting => "wait",
        PartState::Thinking | PartState::Writing => "run",
        PartState::Done => "done",
    };
    MemPart {
        name: match part.talks.is_empty() {
            true => tf!("{n} 条记忆", n = part.notes),
            false => (part.talks.iter().map(talk_title))
                .collect::<Vec<_>>()
                .join(tr("、")),
        },
        said,
        state: state.into(),
        talks: (part.talks.iter())
            .map(|head| MemTalk {
                title: talk_title(head),
                note: joined([tf!("{n} 轮", n = head.turns), head.host.clone()]),
            })
            .collect(),
        ops: (part.ops.iter())
            .map(|Glimpse { kind, about }| MemOp {
                tag: tag(*kind).into(),
                about: about.clone(),
            })
            .collect(),
        none: match state == "run" && part.ops.is_empty() {
            true => tr("还没有写出改动").into(),
            false => String::new(),
        },
    }
}

/// 正在整理的是这个项目时才有。
pub fn progress(book: &Book, clock: Clock) -> Option<MemRun> {
    let run = (book.run.as_ref()).filter(|run| run.key == book.place.key)?;
    let parts: Vec<MemPart> = run.parts.iter().map(|one| part(one, clock)).collect();
    let now = parts.iter().find(|part| part.state == "run");
    let now = now.map_or(String::new(), |part| part.said.clone());
    let named = (run.using.as_ref()).map(|using| pick::choice_line(&run.called, using));
    // 旧版的主机不报什么时候开始的
    let time = (run.since > 0).then(|| duration(spent(run.since, clock)));
    Some(MemRun {
        since: run.since,
        line: joined([run_text(run), now.clone()]),
        now,
        title: tf!("正在整理 {name}", name = book.place.name),
        about: joined([
            named.unwrap_or_default(),
            time.map_or(String::new(), |time| tf!("已用 {time}", time)),
        ]),
        parts,
    })
}

/// 整理的一处改动。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemStep {
    /// 第几条，交给 `memory.undo`
    pub at: u32,
    /// 「新增」「修改」「归档」
    pub tag: String,
    pub about: String,
    /// 说明改过：原来的；没改的空着
    pub was: String,
    pub why: String,
    /// 「待确认」「已撤销」「整理后已修改，未撤销」；做了的空着
    pub state: String,
    /// 能撤销、能采用
    pub undo: bool,
    pub accept: bool,
    /// 前后差在哪
    pub view: FileView,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemTidied {
    /// 「整理结果」「整理未完成」
    pub title: String,
    /// 停在半路的原因；做完了的空着
    pub trouble: String,
    /// 没做完的再整理一次：「继续整理…」，什么都没存下的「整理…」；做完了的空着
    pub again: String,
    /// 「新增 2 · 修改 1 · 索引 1,860 → 1,710 token · 约用 29,000 token」
    pub line: String,
    /// 「另有 3 个会话未整理」；没有的空着
    pub left: String,
    pub steps: Vec<MemStep>,
    /// 有能撤销的
    pub undo: bool,
}

/// 拿来对比的：说明一行，原话、正文。
fn whole(note: &Option<Note>) -> String {
    let Some(note) = note else {
        return String::new();
    };
    let mut made = format!("{}\n\n", note.about);
    if !note.quote.is_empty() {
        made.push_str(&format!("> {}\n\n", note.quote));
    }
    made + note.text.trim_end() + "\n"
}

/// `steps`：这一次的全部，找并进去的那条写的什么。
fn step(at: usize, step: &Step, steps: &[Step]) -> MemStep {
    let shown = step.new.as_ref().or(step.old.as_ref());
    let about = shown.map_or(step.name.clone(), |note| note.about.clone());
    let was = match (&step.old, &step.new) {
        (Some(old), Some(new)) if old.about != new.about => old.about.clone(),
        _ => String::new(),
    };
    let (old, new) = (whole(&step.old), whole(&step.new));
    let hunks = hunks(&old, &new);
    let into = steps.iter().find(|one| one.name == step.into);
    let into = into
        .and_then(|one| one.new.as_ref())
        .map(|note| &note.about);
    MemStep {
        at: at as u32,
        tag: match step.into.is_empty() {
            true => tag(step.kind).into(),
            false => trc("记忆", "合并").into(),
        },
        about,
        was,
        why: match (step.host.as_str(), step.into.as_str()) {
            ("", "") => step.why.clone(),
            ("", name) => joined([
                tf!("并入「{about}」", about = into.map_or(name, |about| about)),
                step.why.clone(),
            ]),
            (host, _) => joined([only_text(host), step.why.clone()]),
        },
        state: match step.state {
            StepState::Done => "",
            StepState::Asked => tr("待确认"),
            StepState::Undone => tr("已撤销"),
            StepState::Moved => tr("整理后已修改，未撤销"),
        }
        .into(),
        undo: step.state == StepState::Done,
        accept: step.state == StepState::Asked,
        view: file_diff(
            &format!("{}.md", step.name),
            EditOp::Update,
            &hunks,
            counts(&hunks),
            LINES,
        ),
    }
}

/// 标题已经写着「整理未完成」：去掉原因前面的那一句。
fn reason(trouble: &str) -> String {
    let (_, why) = (trouble.split_once(['：', ':'])).unwrap_or(("", trouble));
    let mut chars = why.trim_start().chars();
    (chars.next()).map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// 看结果。看着它做完的，`since` 是那一次什么时候开始的，`trouble` 是项目上写着的没成的原因：那一次什么都没存下的，
/// 不把上次的结果当成它的。直接来看的是 0 和空的。
pub fn tidied(made: &Tidied, since: u64, trouble: &str) -> MemTidied {
    if made.at < since {
        let failed = !trouble.is_empty();
        return MemTidied {
            title: match failed {
                true => tr("整理未完成").into(),
                false => tr("整理结果").into(),
            },
            trouble: reason(trouble),
            again: match failed {
                true => tidy_label().into(),
                false => String::new(),
            },
            line: match failed {
                true => String::new(),
                false => tr("没有改动").into(),
            },
            ..MemTidied::default()
        };
    }
    let all = |is: &dyn Fn(&Step) -> bool| {
        let done = |step: &&Step| !matches!(step.state, StepState::Asked | StepState::Undone);
        (made.steps.iter().filter(done))
            .filter(|step| is(step))
            .count()
    };
    let count = |kind: StepKind| all(&|step| step.kind == kind && step.into.is_empty());
    let asked = |step: &&Step| step.state == StepState::Asked;
    let steps: Vec<MemStep> = (made.steps.iter().enumerate())
        .map(|(at, one)| step(at, one, &made.steps))
        .collect();
    let index = tf!(
        "索引 {before} → {after} token",
        before = num(made.before),
        after = num(made.after)
    );
    let whole = made.trouble.is_empty();
    MemTidied {
        title: match whole {
            true => tr("整理结果").into(),
            false => tr("整理未完成").into(),
        },
        trouble: reason(&made.trouble),
        again: match whole || made.left == 0 {
            true => String::new(),
            false => tr("继续整理…").into(),
        },
        line: match made.at {
            0 => tr("尚未整理").into(),
            _ => joined([
                match steps.is_empty() {
                    true => tr("没有改动").into(),
                    false => String::new(),
                },
                some(count(StepKind::Add), |n| tf!("新增 {n}", n)),
                some(count(StepKind::Edit), |n| tf!("修改 {n}", n)),
                some(all(&|step| !step.into.is_empty()), |n| tf!("合并 {n}", n)),
                some(count(StepKind::Archive), |n| tf!("归档 {n}", n)),
                some(count(StepKind::Only), |n| tf!("限定 {n}", n)),
                some(made.steps.iter().filter(asked).count(), |n| {
                    tf!("{n} 条待确认", n)
                }),
                index,
                tf!("约用 {n} token", n = num(made.used)),
            ]),
        },
        left: some(made.left, |n| tf!("另有 {n} 个会话未整理", n)),
        undo: steps.iter().any(|step| step.undo),
        steps,
    }
}

/// 「整理…」：和整理提交的「整理…」译得不一样。
pub fn tidy_label() -> &'static str {
    trc("记忆", "整理…")
}

#[cfg(test)]
mod tests {
    use fr_core::memory::{Named, Run};
    use fr_core::oneshot::Able;

    use super::*;

    const DAY: u64 = 86_400;
    const CLOCK: Clock = Clock {
        now: 10 * DAY * 1000,
        offset: 0,
    };

    fn place() -> Place {
        Place {
            key: "github.com/a/web".into(),
            name: "web".into(),
            dir: "/src/web".into(),
            on: true,
            count: 36,
            archived: 2,
            tokens: 1860,
            talks: 3,
            tidied: 9 * DAY,
            ..Place::default()
        }
    }

    fn at(host: &str, name: &str) -> Seat {
        Seat {
            machine: host.into(),
            host: format!("host-{host}"),
            name: name.into(),
            dir: format!("/{host}/{name}"),
            live: true,
            ..Seat::default()
        }
    }

    fn zh() -> impl Sized {
        fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh))
    }

    #[test]
    fn 没同意写配置文件的程序_有项目开着才提() {
        let _zh = zh();
        let agy = fr_core::mcp::Seat {
            id: "agy".into(),
            name: "Antigravity".into(),
            writes: "~/.gemini/config/mcp_config.json".into(),
            ..Default::default()
        };
        let codex = fr_core::mcp::Seat {
            id: "codex".into(),
            name: "Codex".into(),
            state: SeatState::Absent,
            ..Default::default()
        };
        let mut shelf = Shelf {
            on: true,
            projects: vec![place()],
            seats: vec![codex, agy],
            ..Shelf::default()
        };
        let one = home(&shelf, "nope").pending.remove(0);
        assert_eq!(one.id, "agy");
        assert_eq!(one.title, "Antigravity 尚不能使用记忆");
        assert_eq!(one.note, "需要写入 ~/.gemini/config/mcp_config.json");
        assert_eq!(one.ask.title, "写入 Antigravity 的配置？");
        // 要先同意的列在上面，不再给开关；关掉的不提
        let programs = |shelf: &Shelf| -> Vec<(String, bool, String)> {
            (home(shelf, "").programs.into_iter())
                .map(|one| (one.id, one.on, one.note))
                .collect()
        };
        assert_eq!(
            programs(&shelf),
            [("codex".into(), true, "未安装".to_string())]
        );
        shelf.off = vec!["agy".into()];
        assert!(home(&shelf, "").pending.is_empty());
        assert_eq!(programs(&shelf)[1].1, false);
        shelf.off.clear();
        shelf.on = false;
        assert!(home(&shelf, "").pending.is_empty());
    }

    #[test]
    fn 清单_开着的写用了多少_没开的写已有几条() {
        let _zh = zh();
        let mut shelf = Shelf {
            projects: vec![
                Place {
                    left: 2,
                    news: 1,
                    asked: 1,
                    ..place()
                },
                Place {
                    key: "api".into(),
                    name: "api".into(),
                    count: 0,
                    archived: 0,
                    own: 12,
                    ..place()
                },
                Place {
                    on: false,
                    key: "old".into(),
                    also: vec!["older".into()],
                    name: "old".into(),
                    ..place()
                },
                Place {
                    dir: String::new(),
                    key: "elsewhere".into(),
                    ..place()
                },
            ],
            on: true,
            skip: vec!["older".into()],
            named: vec![Named {
                key: "older".into(),
                name: "old".into(),
                hosts: vec!["dev".into(), "nas".into()],
            }],
            ..Shelf::default()
        };
        let page = home(&shelf, "");
        let one = &page.rows[0];
        assert_eq!(one.line, "36 条记忆 · 索引 62%");
        let with = |list: &[(&str, &str)]| {
            let seats = [("m1", "web")].iter().chain(list);
            let seats = seats.map(|(host, name)| at(host, name)).collect();
            project(&Place { seats, ..place() }, true, None)
        };
        assert!(with(&[("m1", "docs")]).line.ends_with(" · 与 docs 共用"));
        assert!((with(&[("nas", "app")]).line).ends_with(" · 与 host-nas 上的 app 共用"));
        let two = with(&[("m1", "docs"), ("nas", "app")]);
        assert!(two.line.ends_with(" · 与 2 个项目共用"));
        assert_eq!(two.mates, "docs · /m1/docs\nhost-nas 上的 app · /nas/app");
        assert_eq!(
            (&*one.full, &*one.talks, &*one.asked),
            ("索引已满", "3 个会话未整理", "1 条待确认")
        );
        assert!(one.on && one.news && one.tidy == "整理…" && one.open);
        assert_eq!(page.idle, "另有 1 个项目暂无记忆");
        let two = &page.rows[1];
        assert_eq!((two.on, &*two.line), (false, "已排除，内容保留"));
        assert!(two.open && two.tidy.is_empty() && two.talks.is_empty());
        let three = &page.rows[2];
        assert_eq!(three.line, "36 条记忆 · 索引 62%");
        assert_eq!((page.on, &*page.note), (true, ""));
        assert_eq!((page.all, &*page.range), (true, "所有项目，排除 1 个"));
        let name = &page.names[0];
        assert_eq!(
            (&*name.key, &*name.name, &*name.host),
            ("older", "old", "dev、nas")
        );
        assert_eq!(page.names_add, "排除项目…");
        assert_eq!(chosen(&shelf), ["old"]);
        let spaces = |dir: &str| vec![format!("in {dir}")];
        let api = &choices(&shelf, spaces)[1];
        assert_eq!((&*api.id, &*api.note), ("api", "Claude Code 已有 12 条"));
        assert_eq!(api.groups, [format!("in {}", place().dir)]);
        assert!(!page.filter && !page.busy);
        assert_eq!(
            side(&shelf),
            MemSide {
                on: true,
                count: 3,
                need: "1 个项目的索引已满".into()
            }
        );
        // 只用选着的几个；总开关关着也看得到有什么
        let picked = home(
            &Shelf {
                range: Range::Picked,
                named: Vec::new(),
                on: false,
                ..shelf.clone()
            },
            "",
        );
        assert_eq!((picked.all, &*picked.range), (false, "仅 0 个项目"));
        assert_eq!(
            (&*picked.names_none, &*picked.names_add),
            ("未选择项目", "选择项目…")
        );
        assert_eq!(picked.note, "已有内容保留");
        assert_eq!(picked.rows[1].line, "未选择，内容保留");

        // 正在整理的只写整理到哪了
        shelf.run = Some(Run {
            key: place().key,
            all: 3,
            ..Run::default()
        });
        let one = home(&shelf, "WEB").rows.remove(0);
        assert_eq!(one.run, "正在整理… 1/3");
        assert!(one.full.is_empty() && one.tidy.is_empty() && !one.news);
        assert!(home(&shelf, "nope").rows.is_empty());
        shelf.projects = vec![place(); 9];
        assert!(home(&shelf, "nope").filter, "筛没了也留着框");
    }

    #[test]
    fn 自动整理的设置() {
        let _zh = zh();
        let setting = Setting {
            chosen: None,
            using: Some(Choice {
                program: "claude".into(),
                model: "haiku".into(),
                ..Choice::default()
            }),
            programs: vec![Able {
                program: "codex".into(),
                installed: true,
                command: "codex".into(),
                ..Able::default()
            }],
        };
        let now = Setup::default();
        let view = setup(&now, Some(&setting));
        assert_eq!((&*view.every, &*view.floor), ("每天", "30%"));
        assert_eq!(view.model, "沿用一次性问答 · Claude Code · haiku");
        assert!(view.follows && view.seats.len() == 1);
        let labels = |list: &[MemPick]| {
            let labels: Vec<_> = list.iter().map(|one| one.label.clone()).collect();
            labels.join(" ")
        };
        assert_eq!(labels(&view.everys), "每 6 小时 每天 每 3 天 每周");
        assert_eq!(labels(&view.floors), "不检查 20% 30% 50%");

        let next = set(
            &now,
            &MemSet {
                every: Some(12),
                program: Some("codex".into()),
                seat: "@codex".into(),
                effort: "high".into(),
                ..MemSet::default()
            },
        );
        assert_eq!((next.floor, next.auto), (30, false), "没说的不动");
        let view = setup(&next, Some(&setting));
        assert_eq!((&*view.model, &*view.every), ("Codex · 高", "每 12 小时"));
        assert_eq!((&*view.now.seat, &*view.now.effort), ("@codex", "high"));
        assert!(view.slow.is_empty());
        let deep = MemSet {
            program: Some("codex".into()),
            effort: "max".into(),
            ..MemSet::default()
        };
        assert!(setup(&set(&now, &deep), None).slow.contains("几分钟"));
        assert_eq!(next.model.clone().unwrap_or_default().preset, "");
        assert!(!view.follows && view.everys.len() == 5);
        let back = MemSet {
            program: Some(String::new()),
            ..MemSet::default()
        };
        assert_eq!(set(&next, &back).model, None);
        let host = |name: &str| Host {
            name: name.into(),
            ..Host::default()
        };
        let mut shelf = Shelf {
            hosts: ["study", "nas", "dev"].map(host).into(),
            ..Shelf::default()
        };
        let note = |shelf: &Shelf| model_note(shelf, Some(&setting));
        assert_eq!(note(&shelf), "手动整理也使用此模型", "都没报过");
        shelf.hosts[0].can = Some(vec!["claude".into(), "codex".into()]);
        shelf.hosts[1].can = Some(vec!["codex".into()]);
        assert_eq!(note(&shelf), "手动整理也使用此模型 · 仅 study 可用");
        shelf.setup = next.clone();
        assert_eq!(note(&shelf), "手动整理也使用此模型", "都有 Codex");

        assert_eq!(setup(&now, None).model, "沿用一次性问答");
        assert_eq!(
            setup(&now, Some(&Setting::default())).model,
            "没有可用的程序"
        );
    }

    #[test]
    fn 一个项目_置顶的在前_再按分类() {
        let _zh = zh();
        let one = |name: &str, kind: Kind, by: &str| Item {
            name: name.into(),
            about: format!("about {name}"),
            kind,
            by: by.into(),
            at: 9 * DAY + 60,
            ..Item::default()
        };
        let mut pinned = one("p", Kind::Reference, "you");
        pinned.pinned = true;
        let mut out = one("c", Kind::Project, "tidy");
        out.out = true;
        let mut old = one("d", Kind::Project, "claude");
        old.archived = true;
        let whole = Book {
            place: Place { left: 1, ..place() },
            items: vec![pinned, one("a", Kind::Feedback, "codex"), out, old],
            held: vec![("k.md".into(), 3)],
            ..Book::default()
        };
        let page = book(&whole, CLOCK);
        assert_eq!(page.note, "36 条记忆 · 索引 1,860/3,000 token");
        assert_eq!(page.last, "上次整理：昨天 00:00");
        assert_eq!(page.full, "索引已满，1 条未放入，会话开始时不加载。");
        assert_eq!(page.held, "1 个文件疑似含有密钥，未共用");
        assert_eq!(page.holds, ["k.md：第 3 行"]);
        let titles: Vec<_> = page.lives.iter().map(|group| &*group.title).collect();
        assert_eq!(titles, ["已置顶", "你的要求", "项目"]);
        // 只是写不下说明的不算满：名称在索引里，会话看得到
        let mut named = whole.clone();
        (named.place.left, named.place.named) = (0, 1);
        (named.items[2].out, named.items[2].named) = (false, true);
        let named = book(&named, CLOCK);
        assert_eq!(
            named.note,
            "36 条记忆 · 索引 1,860/3,000 token · 1 条仅列名称"
        );
        assert_eq!((&*named.full, &*named.project.full), ("", ""));
        assert_eq!(named.lives[2].items[0].mark, "仅列名称");
        assert_eq!(page.lives[0].items[0].by.text, "手动添加");
        let codex = &page.lives[1].items[0].by;
        assert!(codex.text == "Codex" && !codex.logo.is_empty());
        assert_eq!(page.lives[2].items[0].mark, "未放入索引");
        assert_eq!(page.keeps[0].items[0].mark, "", "标签上写着了");
        assert_eq!(found(&whole, CLOCK)[3].mark, "已归档");
        assert_eq!(seat(&whole), "36");
        assert_eq!(seat(&Book::default()), "未开启");
        let unused = Book {
            main: true,
            ..Book::default()
        };
        assert_eq!(seat(&unused), "未在此项目中使用");
    }

    #[test]
    fn 在几台主机上的_写是哪台的_用于哪台() {
        let _zh = zh();
        let mut whole = Book {
            place: Place {
                seats: vec![at("m1", "web"), at("nas", "app")],
                ..place()
            },
            items: vec![
                Item {
                    name: "a".into(),
                    host: "host-m1".into(),
                    only: "nas".into(),
                    only_name: "host-nas".into(),
                    ..Item::default()
                },
                Item {
                    name: "b".into(),
                    host: "host-nas".into(),
                    ..Item::default()
                },
            ],
            ..Book::default()
        };
        let page = book(&whole, CLOCK);
        let hosts: Vec<_> = page.seats.iter().map(|seat| &*seat.host).collect();
        assert_eq!(hosts, ["host-m1", "host-nas"]);
        let fors: Vec<_> = (page.fors.iter())
            .map(|one| (&*one.machine, &*one.label))
            .collect();
        assert_eq!(
            fors,
            [
                ("", "所有主机"),
                ("m1", "仅 host-m1"),
                ("nas", "仅 host-nas")
            ]
        );
        let items = &page.lives[0].items;
        assert_eq!((&*items[0].mark, &*items[0].only), ("仅 host-nas", "nas"));
        assert_eq!((&*items[1].mark, &*items[1].host), ("", "host-nas"));

        // 里面有路径、又给各台用的：说一声，能改成只用于写它的那台
        let mut one = Note {
            name: "b".into(),
            text: "见 /home/a/web".into(),
            host: "nas".into(),
            ..Note::default()
        };
        let view = note(&one.clone().into(), Some(&whole), CLOCK);
        assert!(view.tied.contains("host-nas 上的路径"), "{}", view.tied);
        assert_eq!((&*view.tie, &*view.tie_to), ("改为仅 host-nas", "nas"));
        one.only = "nas".into();
        assert_eq!(note(&one.clone().into(), Some(&whole), CLOCK).tied, "");

        // 只在一台上的：这几样都不写。别的主机后来去掉了它、还有只用于那台的，照样能改
        whole.place.seats.pop();
        assert_eq!(book(&whole, CLOCK).seats, []);
        assert_eq!(book(&whole, CLOCK).fors.len(), 3);
        whole.items.remove(0);
        let page = book(&whole, CLOCK);
        assert!(page.fors.is_empty() && page.lives[0].items[0].host.is_empty());
        one.only = String::new();
        assert_eq!(note(&one.clone().into(), Some(&whole), CLOCK).tied, "");
    }

    #[test]
    fn 几台主机_开启写各台几条_整理写各台几个_名单按主机分() {
        let _zh = zh();
        let host = |name: &str, own: usize, live: bool| Host {
            machine: name.into(),
            name: name.into(),
            own,
            live,
            can: None,
        };
        let mut shelf = Shelf {
            hosts: vec![
                host("dev", 103, true),
                host("nas", 60, false),
                host("pi", 0, true),
            ],
            projects: vec![Place {
                seats: vec![at("nas", "web"), at("pi", "web")],
                ..place()
            }],
            ..Shelf::default()
        };
        assert_eq!(
            turning_on(&shelf).import,
            "导入 Claude Code 已有的记忆：dev 103 条、nas 60 条（上线后导入）"
        );
        let spaces = |_: &str| vec!["ws".to_string()];
        assert_eq!(choices(&shelf, spaces)[0].groups, ["nas", "pi"]);
        assert_eq!(hosts(&shelf).len(), 3);
        shelf.hosts.truncate(1);
        assert_eq!(choices(&shelf, spaces)[0].groups, ["ws"]);
        assert!(hosts(&shelf).is_empty());

        let talks = |mine: usize, far: usize| {
            let mut seats = vec![at("m1", "web"), at("nas", "app")];
            (seats[0].talks, seats[1].talks, seats[1].live) = (mine, far, false);
            Place { seats, ..place() }
        };
        let lead = |place: &Place| tidying(place, None).lead;
        assert_eq!(
            lead(&talks(4, 2)),
            "读取未整理的会话（host-m1 4 个、host-nas 2 个（离线，未包含）） · 精简现有的 36 条记忆"
        );
        // 只有离线的那台上有：只能精简现有的
        assert_eq!(lead(&talks(0, 2)), "精简现有的 36 条记忆");
    }

    #[test]
    fn 改以前先问的几句() {
        let _zh = zh();
        let place = Place {
            own: 163,
            own_tokens: 15_000,
            ..place()
        };
        let empty = Place {
            count: 0,
            archived: 0,
            ..place.clone()
        };
        let shelf = |projects: Vec<Place>| Shelf {
            projects,
            ..Shelf::default()
        };
        let on = turning_on(&shelf(vec![place.clone(), empty.clone(), empty]));
        assert_eq!(
            on.import,
            "导入 Claude Code 已有的记忆：2 个项目，共 326 条"
        );
        assert!(on.import_on.starts_with("原文件保留。") && !on.import_off.is_empty());
        // 编号就是 `memory.switch` 认的
        for way in &on.ranges {
            let range: Result<Range, _> = serde_json::from_value(serde_json::json!(way.code));
            assert!(range.is_ok(), "{}", way.code);
        }
        let on = turning_on(&shelf(vec![place.clone()]));
        assert_eq!((&*on.import, &*on.import_on), ("", ""), "有内容的不用导");
        assert_eq!(turning_off().title, "关闭记忆？");
        let tidy = tidying(&place, Some("修登录"));
        let codes: Vec<_> = tidy.scopes.iter().map(|one| &*one.code).collect();
        assert!(codes == ["session", "new"] && tidy.lead.is_empty());
        let whole = "读取 3 个未整理的会话 · 精简现有的 36 条记忆";
        assert_eq!(tidy.scopes[1].note, whole);
        // 不是从会话里点开的没得选
        let tidy = tidying(&place, None);
        assert!(tidy.lead == whole && tidy.scopes.is_empty());
        let never = Place {
            tidied: 0,
            count: 0,
            ..place
        };
        assert_eq!(tidying(&never, None).lead, "读取最近 30 天的 3 个会话");
        let ask = removal("发版前先测", "NAS 上的也将删除。");
        assert!(ask.body.starts_with("将删除「发版前先测」") && ask.body.contains("NAS"));

        let mut draft = MemDraft {
            about: " a ".into(),
            code: "user".into(),
            ..MemDraft::default()
        };
        assert!(!ready(&draft));
        draft.text = "b".into();
        assert!(ready(&draft));
        let made = save("k", &draft);
        assert_eq!((&*made.about, made.kind), ("a", Kind::User));
    }

    #[test]
    fn 与其他项目共用_按主机分_说清合并还是分开() {
        let _zh = zh();
        let peer = |machine: &str, name: &str, on: bool| Peer {
            machine: machine.into(),
            host: format!("host-{machine}"),
            name: name.into(),
            dir: format!("/src/{name}"),
            on,
            sure: on,
            ..Peer::default()
        };
        let all = Peers {
            place: "k".into(),
            name: "web".into(),
            list: vec![
                peer("m2", "web", true),
                peer("m2", "docs", false),
                peer("m3", "site", false),
            ],
        };
        let view = peers(&all);
        assert_eq!((&*view.title, view.items.len()), ("与 web 共用记忆", 3));
        assert_eq!(view.on, ["m2//src/web"]);
        assert_eq!(view.items[0].note, "/src/web · 同一仓库");
        assert_eq!(view.items[2].groups, ["m3"]);
        assert!(view.groups.iter().any(|group| group.name == "host-m3"));
        assert!(sharing(&all, &view.on).starts_with("不论名称和位置"));
        let on = vec![view.items[2].id.clone()];
        assert_eq!(
            sharing(&all, &on),
            "与所选的 1 个项目合并，在各主机间同步。取消与 1 个项目共用，各自写入的记忆归各自的项目。"
        );
        let made = share(&all, &on);
        assert_eq!(
            (&*made.key, &made.with[..]),
            ("k", &[("m3".to_string(), "/src/site".to_string())][..])
        );
    }

    #[test]
    fn 正在整理_一批批写到哪了_时间照现在算() {
        let _zh = zh();
        let head = |title: &str, host: &str| Head {
            title: title.into(),
            turns: 12,
            host: host.into(),
        };
        let now = CLOCK.now / 1000;
        let op = Glimpse {
            kind: StepKind::Edit,
            about: "先出原型".into(),
        };
        let run = Run {
            key: place().key,
            done: 1,
            all: 4,
            since: now - 200,
            using: Some(Choice {
                program: "claude".into(),
                model: "opus".into(),
                effort: "max".into(),
                ..Choice::default()
            }),
            called: "工作".into(),
            parts: vec![
                Part {
                    state: PartState::Done,
                    talks: vec![head("代理", ""), head("", "dev")],
                    spent: 114,
                    ops: vec![op.clone()],
                    ..Part::default()
                },
                Part {
                    state: PartState::Writing,
                    talks: vec![head("浏览器", "")],
                    since: now - 73,
                    ops: vec![op],
                    ..Part::default()
                },
                Part {
                    state: PartState::Thinking,
                    notes: 45,
                    since: now + 5,
                    ..Part::default()
                },
                Part::default(),
            ],
        };
        let mut page = Book {
            place: place(),
            run: Some(run),
            ..Book::default()
        };
        let view = progress(&page, CLOCK).unwrap();
        assert_eq!(view.line, "正在整理… 2/4 · 正在写第 2 处 · 1:13");
        assert_eq!(view.title, "正在整理 web");
        assert_eq!(view.about, "工作 · opus · 最高 · 已用 3 分 20 秒");
        let said: Vec<_> = (view.parts.iter())
            .map(|part| (&*part.state, &*part.name, &*part.said))
            .collect();
        assert_eq!(
            said,
            [
                ("done", "代理、未命名的对话", "1 处改动 · 1 分 54 秒"),
                ("run", "浏览器", "正在写第 2 处 · 1:13"),
                // 两台的钟差几秒的不写成负的
                ("run", "45 条记忆", "正在思考 · 0:00"),
                ("wait", "0 条记忆", "等待中"),
            ]
        );
        assert_eq!(view.parts[0].talks[1].note, "12 轮 · dev");
        let op = &view.parts[1].ops[0];
        assert_eq!((&*op.tag, &*op.about), ("修改", "先出原型"));
        let none: Vec<bool> = (view.parts.iter())
            .map(|part| part.none.is_empty())
            .collect();
        assert_eq!(none, [true, true, false, true]);
        // 旧版的主机只报做到第几批
        page.run = Some(Run {
            key: place().key,
            all: 3,
            ..Run::default()
        });
        let old = progress(&page, CLOCK).unwrap();
        assert_eq!((&*old.line, &*old.about), ("正在整理… 1/3", ""));
        // 整理的是别的项目
        page.place.key = "other".into();
        assert!(progress(&page, CLOCK).is_none());
    }

    #[test]
    fn 停在半路的_写明原因_能接着整理() {
        let _zh = zh();
        let why = "整理未完成：第 3 批，Codex 响应超时。已完成的 2 批已保存。";
        let mut one = Place {
            trouble: why.into(),
            halted: true,
            news: 3,
            ..place()
        };
        let view = |place: &Place| project(place, true, None);
        let row = view(&one);
        assert_eq!((&*row.trouble, &*row.tidy), (why, "继续整理…"));
        assert!(
            row.warn && row.halted && !row.news,
            "和「整理完成」不一起出"
        );
        // 自己取消的、一批都没做完的
        (one.cancelled, one.halted) = (true, false);
        assert!(!view(&one).warn && view(&one).tidy == "整理…");
        (one.count, one.talks) = (0, 0);
        assert_eq!(view(&one).tidy, "");

        let mut made = Tidied {
            at: 50,
            left: 4,
            trouble: why.into(),
            ..Tidied::default()
        };
        // 直接来看的、看着它停下的都一样
        for since in [0, 40] {
            let view = tidied(&made, since, why);
            let short = "第 3 批，Codex 响应超时。已完成的 2 批已保存。";
            assert_eq!((&*view.title, &*view.trouble), ("整理未完成", short));
            assert_eq!(view.again, "继续整理…");
        }
        made.trouble.clear();
        let view = tidied(&made, 0, "");
        assert_eq!((&*view.title, &*view.again), ("整理结果", ""));
        // 看着它做、什么都没存下的：存着的是上一次的
        let view = tidied(&made, 60, "整理未完成：Codex 未登录");
        assert_eq!((&*view.title, &*view.again), ("整理未完成", "整理…"));
        assert!(view.trouble == "Codex 未登录" && view.line.is_empty());
        let view = tidied(&made, 60, "");
        assert_eq!((&*view.title, &*view.line), ("整理结果", "没有改动"));
    }

    #[test]
    fn 整理结果_逐条写做了什么_能不能撤销() {
        let _zh = zh();
        let note = |about: &str, text: &str| {
            Some(Note {
                name: "a".into(),
                about: about.into(),
                text: text.into(),
                ..Note::default()
            })
        };
        let made = Tidied {
            at: 5,
            before: 1860,
            after: 1710,
            used: 29_000,
            left: 2,
            trouble: String::new(),
            steps: vec![
                Step {
                    kind: StepKind::Add,
                    name: "a".into(),
                    new: note("新的", "正文"),
                    ..Step::default()
                },
                Step {
                    kind: StepKind::Edit,
                    state: StepState::Asked,
                    name: "b".into(),
                    old: note("旧说明", "正文"),
                    new: note("新说明", "正文"),
                    ..Step::default()
                },
                Step {
                    kind: StepKind::Only,
                    name: "d".into(),
                    why: "路径".into(),
                    new: note("日志在哪", "正文"),
                    host: "nas".into(),
                    ..Step::default()
                },
                Step {
                    kind: StepKind::Archive,
                    state: StepState::Moved,
                    name: "c".into(),
                    why: "已过期".into(),
                    old: note("旧的", "正文"),
                    ..Step::default()
                },
            ],
        };
        let view = tidied(&made, 0, "");
        assert_eq!(
            view.line,
            "新增 1 · 归档 1 · 限定 1 · 1 条待确认 · 索引 1,860 → 1,710 token · 约用 29,000 token"
        );
        assert_eq!(view.left, "另有 2 个会话未整理");
        assert!(view.undo && view.steps[0].undo && view.steps[1].accept);
        assert_eq!(
            (&*view.steps[1].about, &*view.steps[1].was),
            ("新说明", "旧说明")
        );
        assert_eq!(
            (view.steps[1].view.added, view.steps[1].view.removed),
            (1, 1)
        );
        assert_eq!(
            (&*view.steps[2].tag, &*view.steps[2].why),
            ("限定", "仅 nas · 路径")
        );
        assert_eq!(view.steps[3].state, "整理后已修改，未撤销");
        assert_eq!(view.steps[3].about, "旧的");
        assert_eq!(tidied(&Tidied::default(), 0, "").line, "尚未整理");
    }
}
