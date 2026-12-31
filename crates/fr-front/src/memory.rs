//! 「管理此主机 → 记忆」、右侧栏点开的同一份：主机给的 [`Shelf`]、[`Book`] 写成界面上的字，三端共用。规则在
//! [`fr_core::memory`]。
//!
//! 记忆变了、整理有进展，主机都推一次（`store.sync` 加一），页面重读；这里不记状态。

use fr_core::agent::{EditOp, counts};
use fr_core::i18n::{tr, trc};
use fr_core::ledger::MEMORY;
use fr_core::memory::{
    Book, INDEX_MOST, Item, Kind, Note, Place, Save, Setup, Shelf, Step, StepKind, StepState,
    Tidied,
};
use fr_core::oneshot::{Choice, Setting};
use fr_core::program::Program;
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::chat::{FileView, file_diff};
use crate::mcp::{self, McpAsk};
use crate::message::{self, WriterProgram};
use crate::pick::{self, AiNow, AiSeat};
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
    pub on: bool,
    /// 名称下面一行：「36 条记忆 · 索引 62%」「未开启」「Claude Code 已有 12 条」
    pub line: String,
    /// 「索引已满」；没满的空着，下面几句一样
    pub full: String,
    /// 「3 个会话未整理」
    pub talks: String,
    /// 「2 条待确认」：上次整理要改的，等人采用
    pub asked: String,
    /// 上次整理没做完的原因
    pub trouble: String,
    /// 「正在整理… 1/3」
    pub run: String,
    /// 整理改了什么，还没看过
    pub news: bool,
    /// 画「整理…」
    pub tidy: bool,
    /// 有内容能看
    pub open: bool,
    /// 能开、能关
    pub turn: bool,
    /// 开以前先问怎么处理 Claude Code 已有的
    pub ask: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemHome {
    pub rows: Vec<MemProject>,
    /// 项目多：给筛选框
    pub filter: bool,
    /// 正在整理某一个：别的先不能整理
    pub busy: bool,
    /// 还用不上记忆的程序
    pub pending: Vec<MemPending>,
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

/// 哪个项目都没开的不提。
fn pending(shelf: &Shelf) -> Vec<MemPending> {
    if !shelf.projects.iter().any(|place| place.on) {
        return Vec::new();
    }
    (shelf.pending.iter())
        .map(|seat| MemPending {
            id: seat.id.clone(),
            title: tf!("{name} 尚不能使用记忆", name = seat.name),
            note: tf!("需要写入 {path}", path = seat.writes),
            ask: mcp::agreeing(seat, true),
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemSide {
    /// 开着的项目
    pub count: u32,
    /// 「2 个项目的索引已满」；空着的不画点
    pub need: String,
}

fn run_text(run: Option<&fr_core::memory::Run>, key: &str) -> String {
    match run.filter(|run| run.key == key) {
        None => String::new(),
        Some(run) if run.all == 0 => tr("正在整理…").into(),
        Some(run) => tf!(
            "正在整理… {n}/{all}",
            // 从 0 数的步数写成第几步
            n = (run.done + 1).min(run.all),
            all = run.all
        ),
    }
}

fn project(place: &Place, run: Option<&fr_core::memory::Run>) -> MemProject {
    let run = run_text(run, &place.key);
    let calm = run.is_empty();
    let count = some(place.count, |n| tf!("{n} 条记忆", n));
    let line = match (place.on, place.dir.is_empty()) {
        (true, _) => joined([
            match place.count {
                0 => tr("暂无记忆").into(),
                _ => count,
            },
            some(place.count, |_| {
                tf!("索引 {n}%", n = place.tokens * 100 / INDEX_MOST)
            }),
            match place.alone {
                true => tr("仅此主机").into(),
                false => String::new(),
            },
        ]),
        (false, true) => joined([tr("此主机上没有此仓库").into(), count]),
        (false, false) => joined([
            tr("未开启").into(),
            match place.again || place.count > 0 {
                true => count,
                false => some(place.own, |n| tf!("Claude Code 已有 {n} 条", n)),
            },
        ]),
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
        full: when(place.left > 0, tr("索引已满").into()),
        talks: when(place.talks > 0, tf!("{n} 个会话未整理", n = place.talks)),
        asked: when(place.asked > 0, tf!("{n} 条待确认", n = place.asked)),
        trouble: when(true, place.trouble.clone()),
        news: place.on && calm && place.news > 0,
        tidy: place.on && calm && (place.count > 0 || place.talks > 0),
        open: place.on || place.count + place.archived > 0,
        turn: !place.dir.is_empty(),
        ask: asks(place),
        run,
    }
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
    MemHome {
        rows: (shelf.projects.iter().filter(hit))
            .map(|place| project(place, run))
            .collect(),
        filter: shelf.projects.len() > MANY,
        busy: run.is_some(),
        pending: pending(shelf),
    }
}

pub fn side(shelf: &Shelf) -> MemSide {
    let on = || shelf.projects.iter().filter(|place| place.on);
    MemSide {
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
    /// 做得了的几家；沿用着时哪家都没选着
    pub programs: Vec<MemWriter>,
    /// 选模型的部件（[`crate::pick`]）列的、选着的：沿用着时照沿用的那个写
    pub seats: Vec<AiSeat>,
    pub now: AiNow,
}

/// 选程序的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemWriter {
    pub id: String,
    pub name: String,
    pub logo: String,
    pub color: String,
    pub installed: bool,
    /// 有哪些模型照它问（`chat.caps`）
    pub command: String,
    pub on: bool,
    /// 选着的模型；空的是默认
    pub model: String,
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
    let programs = setting.map(|setting| {
        message::programs(&Setting {
            using: setup.model.clone(),
            ..setting.clone()
        })
    });
    let writer = |one: WriterProgram| MemWriter {
        id: one.id,
        name: one.name,
        logo: one.logo,
        color: one.color,
        installed: one.installed,
        command: one.command,
        on: one.on,
        model: one.model,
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
        programs: (programs.unwrap_or_default().into_iter())
            .map(writer)
            .collect(),
        seats: setting.map_or(Vec::new(), |setting| pick::oneshot_seats(setting, |_| None)),
        now: setting.map_or(AiNow::default(), |setting| {
            pick::oneshot_now(setting, setup.model.as_ref().or(usual))
        }),
    }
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

/// 谁写的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemBy {
    /// 「手动添加」「整理时添加」「Codex」
    pub text: String,
    /// 程序的图标；不是程序写的空着
    pub logo: String,
}

fn by(code: &str) -> MemBy {
    let program = Program::by_id(code);
    let logo = program.map(|program| program.logo.unwrap_or("bot"));
    MemBy {
        text: match (code, program) {
            ("you", _) => tr("手动添加").into(),
            ("tidy", _) => tr("整理时添加").into(),
            (_, Some(program)) => program.name.into(),
            (code, None) => code.into(),
        },
        logo: logo.unwrap_or_default().into(),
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
    /// 「内容冲突」「未放入索引」；搜出来的归档了的是「已归档」
    pub mark: String,
    pub warn: bool,
    pub pinned: bool,
    pub archived: bool,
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
    /// 「36 条记忆 · 索引 1,860/3,000 token」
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
}

fn item(item: &Item, searching: bool, clock: Clock) -> MemItem {
    let mark = match () {
        _ if item.clash => tr("内容冲突"),
        _ if searching && item.archived => tr("已归档"),
        _ if item.out => tr("未放入索引"),
        _ => "",
    };
    MemItem {
        name: item.name.clone(),
        about: item.about.clone(),
        by: by(&item.by),
        when: clock.when(item.at * 1000),
        mark: mark.into(),
        warn: item.clash,
        pinned: item.pinned,
        archived: item.archived,
    }
}

/// 主机排好了：置顶的在前，再一类一类。
fn groups(items: &[Item], archived: bool, clock: Clock) -> Vec<MemGroup> {
    let mut made: Vec<MemGroup> = Vec::new();
    for one in items.iter().filter(|one| one.archived == archived) {
        let title = match one.pinned {
            true => tr("已置顶"),
            false => kind_label(one.kind),
        };
        match made.iter_mut().find(|group| group.title == title) {
            Some(group) => group.items.push(item(one, false, clock)),
            None => made.push(MemGroup {
                title: title.into(),
                items: vec![item(one, false, clock)],
            }),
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
    let project = project(place, book.run.as_ref());
    MemBook {
        note: joined([tf!("{n} 条记忆", n = place.count), index_text(place)]),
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
        lives: groups(&book.items, false, clock),
        keeps: groups(&book.items, true, clock),
        edit: place.on,
        tidied: place.tidied > 0,
        busy: book.run.is_some(),
        files: book.files.clone(),
        project,
    }
}

/// 搜出来的：连归档的一起，最像的在前。
pub fn found(book: &Book, clock: Clock) -> Vec<MemItem> {
    (book.items.iter())
        .map(|one| item(one, true, clock))
        .collect()
}

/// 右侧栏「记忆」那一行的右边。
pub fn seat(book: &Book) -> String {
    match book.place.on {
        true => book.place.count.to_string(),
        false => tr("未开启").into(),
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
}

pub fn note(note: &Note, clock: Clock) -> MemNote {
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

/// 同步的账上它叫什么（同 kuaid 的 `memory::sync`）：问「别的主机跟不跟着删」用。
pub fn sync_key(project: &str, name: &str) -> String {
    let sum = fr_core::mcp::digest_of(project);
    format!("{MEMORY}:{}-{name}", &sum[..12])
}

/// 删除。`also` 是别的主机跟着删的那一句（[`fr_core::sync_view::also_gone`]），只在这台的是空的。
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemOn {
    pub title: String,
    pub lead: String,
    /// 头一个是默认的；编号交给 `memory.switch` 的 `take`。没有要选的空着，交 `none`
    pub ways: Vec<MemWay>,
}

/// 没开过、Claude Code 已经有了：问怎么处理。
fn asks(place: &Place) -> bool {
    !place.on && !place.again && place.own > 0
}

pub fn turning_on(place: &Place) -> MemOn {
    let title = tf!("开启 {name} 的记忆", name = place.name);
    if !asks(place) {
        return MemOn {
            title,
            lead: tr("在此项目中由 Kuai 启动的各程序共用一份记忆。新会话生效。").into(),
            ways: Vec::new(),
        };
    }
    MemOn {
        title,
        lead: tf!(
            "Claude Code 已有 {n} 条，索引约 {now} token，上限 {most}。导入时复制，原文件保留。",
            n = place.own,
            now = num(place.own_tokens),
            most = num(INDEX_MOST)
        ),
        ways: vec![
            way(
                "tidy",
                tr("导入并整理"),
                tr("消耗额度。缩短索引，归档已过期的内容"),
            ),
            way(
                "copy",
                tr("仅导入"),
                tr("要求和偏好优先放入索引，放不下的归档"),
            ),
            way(
                "none",
                tr("不导入"),
                tr("由 Kuai 启动的 Claude Code 将不再读取原有的记忆"),
            ),
        ],
    }
}

pub fn turning_off(place: &Place) -> MemAsk {
    MemAsk {
        title: tf!("关闭 {name} 的记忆？", name = place.name),
        body: tr("各程序将不再读取和写入。已有内容保留，重新开启后继续使用。").into(),
        action: tr("关闭").into(),
    }
}

// ---------- 整理 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MemTidy {
    pub title: String,
    /// 头一个是默认的。编号：`session` 此会话、`new` 上次整理后的会话、`own` 仅现有记忆
    pub scopes: Vec<MemWay>,
}

/// `session`：从哪个会话里点开的（标题）；不是的空着。
pub fn tidying(place: &Place, session: Option<&str>, clock: Clock) -> MemTidy {
    let since = match place.tidied {
        0 => tr("最近 30 天").to_string(),
        at => tf!("{time} 以后", time = clock.when(at * 1000)),
    };
    let scopes = [
        session.map(|title| way("session", tr("此会话"), title)),
        (place.talks > 0).then(|| {
            let count = tf!("{n} 个会话", n = place.talks);
            way("new", tr("上次整理后的会话"), joined([count, since]))
        }),
        Some(way(
            "own",
            tr("仅现有记忆"),
            tr("合并重复、缩短索引，不读取会话"),
        )),
    ];
    MemTidy {
        title: tf!("整理 {name} 的记忆", name = place.name),
        scopes: scopes.into_iter().flatten().collect(),
    }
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

fn step(at: usize, step: &Step) -> MemStep {
    let shown = step.new.as_ref().or(step.old.as_ref());
    let about = shown.map_or(step.name.clone(), |note| note.about.clone());
    let was = match (&step.old, &step.new) {
        (Some(old), Some(new)) if old.about != new.about => old.about.clone(),
        _ => String::new(),
    };
    let (old, new) = (whole(&step.old), whole(&step.new));
    let hunks = hunks(&old, &new);
    MemStep {
        at: at as u32,
        tag: match step.kind {
            StepKind::Add => tr("新增"),
            StepKind::Edit => trc("记忆", "修改"),
            StepKind::Archive => trc("记忆", "归档"),
        }
        .into(),
        about,
        was,
        why: step.why.clone(),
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

pub fn tidied(made: &Tidied) -> MemTidied {
    let count = |kind: StepKind| {
        let done = |step: &&Step| {
            step.kind == kind && !matches!(step.state, StepState::Asked | StepState::Undone)
        };
        made.steps.iter().filter(done).count()
    };
    let asked = |step: &&Step| step.state == StepState::Asked;
    let steps: Vec<MemStep> = (made.steps.iter().enumerate())
        .map(|(at, one)| step(at, one))
        .collect();
    let index = tf!(
        "索引 {before} → {after} token",
        before = num(made.before),
        after = num(made.after)
    );
    MemTidied {
        line: match made.at {
            0 => tr("尚未整理").into(),
            _ => joined([
                match steps.is_empty() {
                    true => tr("没有改动").into(),
                    false => String::new(),
                },
                some(count(StepKind::Add), |n| tf!("新增 {n}", n)),
                some(count(StepKind::Edit), |n| tf!("修改 {n}", n)),
                some(count(StepKind::Archive), |n| tf!("归档 {n}", n)),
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
    use fr_core::mcp::Seat;
    use fr_core::memory::Run;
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

    fn zh() -> impl Sized {
        fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh))
    }

    #[test]
    fn 没同意写配置文件的程序_有项目开着才提() {
        let _zh = zh();
        let seat = Seat {
            id: "agy".into(),
            name: "Antigravity".into(),
            writes: "~/.gemini/config/mcp_config.json".into(),
            ..Seat::default()
        };
        let mut shelf = Shelf {
            projects: vec![place()],
            pending: vec![seat],
            ..Shelf::default()
        };
        let one = home(&shelf, "nope").pending.remove(0);
        assert_eq!(one.id, "agy");
        assert_eq!(one.title, "Antigravity 尚不能使用记忆");
        assert_eq!(one.note, "需要写入 ~/.gemini/config/mcp_config.json");
        assert_eq!(one.ask.title, "写入 Antigravity 的配置？");
        shelf.projects[0].on = false;
        assert!(home(&shelf, "").pending.is_empty());
    }

    #[test]
    fn 清单_开着的写用了多少_没开的写已有几条() {
        let _zh = zh();
        let mut shelf = Shelf {
            projects: vec![
                Place {
                    left: 2,
                    alone: true,
                    news: 1,
                    asked: 1,
                    ..place()
                },
                Place {
                    on: false,
                    count: 0,
                    archived: 0,
                    own: 12,
                    ..place()
                },
                Place {
                    on: false,
                    dir: String::new(),
                    key: "elsewhere".into(),
                    ..place()
                },
                Place {
                    on: false,
                    again: true,
                    own: 12,
                    ..place()
                },
            ],
            ..Shelf::default()
        };
        let page = home(&shelf, "");
        let one = &page.rows[0];
        assert_eq!(one.line, "36 条记忆 · 索引 62% · 仅此主机");
        assert_eq!(
            (&*one.full, &*one.talks, &*one.asked),
            ("索引已满", "3 个会话未整理", "1 条待确认")
        );
        assert!(one.news && one.tidy && one.open && one.turn && !one.ask);
        let two = &page.rows[1];
        assert_eq!(two.line, "未开启 · Claude Code 已有 12 条");
        assert!(two.ask && !two.open && !two.tidy && two.talks.is_empty());
        let three = &page.rows[2];
        assert_eq!(three.line, "此主机上没有此仓库 · 36 条记忆");
        assert!(three.open && !three.turn);
        let four = &page.rows[3];
        assert_eq!(four.line, "未开启 · 36 条记忆");
        assert!(!four.ask, "以前开过的再开不问");
        assert!(!page.filter && !page.busy);
        assert_eq!(
            side(&shelf),
            MemSide {
                count: 1,
                need: "1 个项目的索引已满".into()
            }
        );

        // 正在整理的只写整理到哪了
        shelf.run = Some(Run {
            key: place().key,
            done: 0,
            all: 3,
        });
        let one = home(&shelf, "WEB").rows.remove(0);
        assert_eq!(one.run, "正在整理… 1/3");
        assert!(one.full.is_empty() && !one.tidy && !one.news);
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
        assert!(view.follows && !view.programs[0].on);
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
        assert_eq!(next.model.clone().unwrap_or_default().preset, "");
        assert!(!view.follows && view.programs[0].on && view.everys.len() == 5);
        let back = MemSet {
            program: Some(String::new()),
            ..MemSet::default()
        };
        assert_eq!(set(&next, &back).model, None);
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
        assert_eq!(page.lives[0].items[0].by.text, "手动添加");
        let codex = &page.lives[1].items[0].by;
        assert!(codex.text == "Codex" && !codex.logo.is_empty());
        assert_eq!(page.lives[2].items[0].mark, "未放入索引");
        assert_eq!(page.keeps[0].items[0].mark, "", "标签上写着了");
        assert_eq!(found(&whole, CLOCK)[3].mark, "已归档");
        assert_eq!(seat(&whole), "36");
        assert_eq!(seat(&Book::default()), "未开启");
        assert!(sync_key("k", "a").ends_with("-a"));
    }

    #[test]
    fn 改以前先问的几句() {
        let _zh = zh();
        let place = Place {
            own: 163,
            own_tokens: 15_000,
            ..place()
        };
        assert!(turning_on(&place).ways.is_empty(), "开着的不用问");
        let on = turning_on(&Place {
            on: false,
            ..place.clone()
        });
        assert_eq!(
            on.lead,
            "Claude Code 已有 163 条，索引约 15,000 token，上限 3,000。导入时复制，原文件保留。"
        );
        // 编号就是 `memory.switch` 认的
        for way in &on.ways {
            let take: Result<fr_core::memory::Take, _> =
                serde_json::from_value(serde_json::json!(way.code));
            assert!(take.is_ok(), "{}", way.code);
        }
        let codes = |tidy: &MemTidy| {
            let codes: Vec<_> = tidy.scopes.iter().map(|one| one.code.clone()).collect();
            codes.join(" ")
        };
        let tidy = tidying(&place, Some("修登录"), CLOCK);
        assert_eq!(codes(&tidy), "session new own");
        assert_eq!(tidy.scopes[1].note, "3 个会话 · 昨天 00:00 以后");
        let idle = Place { talks: 0, ..place };
        assert_eq!(codes(&tidying(&idle, None, CLOCK)), "own");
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
                    kind: StepKind::Archive,
                    state: StepState::Moved,
                    name: "c".into(),
                    why: "已过期".into(),
                    old: note("旧的", "正文"),
                    ..Step::default()
                },
            ],
        };
        let view = tidied(&made);
        assert_eq!(
            view.line,
            "新增 1 · 归档 1 · 1 条待确认 · 索引 1,860 → 1,710 token · 约用 29,000 token"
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
        assert_eq!(view.steps[2].state, "整理后已修改，未撤销");
        assert_eq!(view.steps[2].about, "旧的");
        assert_eq!(tidied(&Tidied::default()).line, "尚未整理");
    }
}
