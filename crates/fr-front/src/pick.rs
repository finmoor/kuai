//! 选哪一家、哪个模型、想多深、多快（[`look`]）；选项目（[`groups`]、[`shown`]）。
//!
//! 对话、新建会话、定时任务、写提交说明、整理记忆选的是同一样东西：三端各画一个部件，列什么、搜索怎么算
//! 对上、换一家和换模型以后退到哪一档、按钮上写什么都在这里。各处只交代从哪读模型（[`AiSource`]）和三条
//! 规矩（[`AiRule`]）。

use std::collections::BTreeMap;

use fr_core::agent::{self, Caps, TIER_STANDARD, Tier};
use fr_core::agent_view::{tier_detail, tier_label};
use fr_core::i18n::tr;
use fr_core::mcp;
use fr_core::memory;
use fr_core::oneshot::{self, Choice, Setting};
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::task::term_efforts;
use fr_core::task_text;
use fr_core::tasks::ModelList;
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::board::{Board, SpaceView, icon_color};
use crate::chat::TierRow;

/// 模型超过这么多才有搜索框
pub const SEARCH_FROM: usize = 12;
/// 没有预设的一家程序的编号：`@codex`
const BARE: char = '@';

/// 第一排的一个：一个预设，没有预设的一家程序，或者只开终端。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiSeat {
    /// 预设的编号；没有预设的是 `@程序`，只开终端的是空的
    pub id: String,
    /// 程序表里的编号；认不出的、只开终端的是空的
    pub program: String,
    pub name: String,
    pub icon: String,
    pub color: String,
    /// 起它的命令：有哪些模型照它问
    pub command: String,
    /// 悬停写的：名字，后面是本周额度用了多少
    pub tip: String,
    /// 现在不能选的原因；能选的是空的
    pub why: String,
}

/// 选着的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiNow {
    /// [`AiSeat::id`]
    pub seat: String,
    /// 空的是「默认」
    pub model: String,
    pub effort: String,
    pub tier: String,
}

/// 模型从哪读来的。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiSource {
    /// 对话的能力（`chat.caps`、会话里报的）。`live`：正开着的对话，换速度会改程序的默认
    Caps {
        caps: Box<Caps>,
        #[serde(default)]
        live: bool,
    },
    /// 主机上读到的列表（`models.list`），开成终端、定时任务用
    List { program: String, list: ModelList },
    /// 内置的别名（Claude Code），和没读到列表时常用的几个
    Known { program: String },
    /// 没有模型可选：只开终端、认不出的程序
    None,
}

/// 各处不一样的三条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiRule {
    /// 有「默认」一行：不指定模型
    pub usual: bool,
    /// 能填列表外的模型
    pub custom: bool,
    /// 没选思考深度时是哪一档；空的写「默认」，选过别的能点回来
    pub effort: String,
}

impl AiRule {
    /// 写提交说明、整理记忆：没选思考深度的用低的。
    pub fn oneshot() -> AiRule {
        AiRule {
            usual: true,
            custom: false,
            effort: oneshot::EFFORT.into(),
        }
    }
}

/// 模型的一行；`id` 空的是「默认」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiRow {
    pub id: String,
    pub name: String,
    pub detail: String,
    /// 在哪一组（「最新版别名」），和上一行不一样时上面写它；没有分组的是空的
    pub group: String,
    pub on: bool,
}

/// 思考深度的一档。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiLevel {
    pub id: String,
    pub name: String,
}

/// 弹层里预设下面的几节，和按钮上写的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AiLook {
    /// 有模型一节；只开终端的没有，下面几样也都没有
    pub models: bool,
    /// 搜过的
    pub rows: Vec<AiRow>,
    pub search: bool,
    pub search_hint: String,
    /// 能用搜索框里的字当模型：按钮上写的；不能的是空的
    pub custom: String,
    /// 一行都没有时写的
    pub empty: String,
    /// 刻度上的各档，从快到深；空着是不能选
    pub efforts: Vec<AiLevel>,
    /// 标着第几档；没有指定的（「默认」）是 -1
    pub effort_at: i32,
    /// 标题右边写的
    pub effort: String,
    /// 能点回「默认」
    pub effort_back: bool,
    /// 空的没有速度一节
    pub tiers: Vec<TierRow>,
    pub tier: String,
    /// 输入框里的按钮：「gpt-6.2-sol · 低」；只开终端的是空的
    pub short: String,
    /// 速度不是标准的那一档的名字；标准的是空的
    pub fast: String,
}

impl AiLook {
    /// 别处的按钮：前面带上是哪一家。
    pub fn full(&self, seat: &str) -> String {
        let parts = [seat, &self.short, &self.fast];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join(" · ")
    }
}

struct Model {
    id: String,
    name: String,
    detail: String,
    group: String,
    efforts: Vec<String>,
    /// 名称里已经写着思考深度：是哪一档
    fixed: String,
    tiers: Vec<Tier>,
    default: bool,
}

/// 这一家能选什么。
#[derive(Default)]
struct Offer {
    models: Vec<Model>,
    /// 选「默认」、填列表外的时能选的思考深度
    efforts: Vec<String>,
    /// 选了模型才能选思考深度
    needs: bool,
    /// 思考深度不能选时写的
    note: String,
    /// 程序设置里的速度档
    tier: String,
    live: bool,
    any: bool,
}

/// 去掉空的那一档：「默认」不在刻度上。
fn levels(list: Vec<String>) -> Vec<String> {
    list.into_iter().filter(|level| !level.is_empty()).collect()
}

fn listed(
    program: Program,
    models: impl Iterator<Item = (String, String, String, String)>,
) -> Offer {
    let note = match program.term_effort() {
        true => String::new(),
        false => tf!("{program} 不支持", program = program.name),
    };
    Offer {
        models: models
            .map(|(id, name, detail, group)| Model {
                efforts: levels(term_efforts(program, &id)),
                fixed: program.effort_in_model(&id).unwrap_or_default().into(),
                name: if name.is_empty() { id.clone() } else { name },
                id,
                detail,
                group,
                tiers: Vec::new(),
                default: false,
            })
            .collect(),
        efforts: levels(term_efforts(program, "")),
        needs: program.effort_needs_model(),
        note,
        any: true,
        ..Offer::default()
    }
}

fn offer(source: &AiSource) -> Offer {
    match source {
        AiSource::None => Offer::default(),
        AiSource::Caps { caps, live } => {
            let models: Vec<Model> = (caps.models.iter())
                .map(|model| Model {
                    id: model.id.clone(),
                    name: model.label().to_string(),
                    detail: model.detail.clone(),
                    group: String::new(),
                    fixed: String::new(),
                    efforts: levels(agent::effort_levels(model)),
                    tiers: model.tiers.clone(),
                    default: model.default,
                })
                .collect();
            let usual = models.iter().find(|one| one.default).or(models.first());
            Offer {
                efforts: usual.map_or(Vec::new(), |model| model.efforts.clone()),
                tier: caps.tier.clone(),
                live: *live,
                any: true,
                models,
                ..Offer::default()
            }
        }
        AiSource::List { program, list } => match Program::by_id(program) {
            Some(program) => listed(
                program,
                (list.models.iter()).map(|one| {
                    (
                        one.id.clone(),
                        one.name.clone(),
                        String::new(),
                        String::new(),
                    )
                }),
            ),
            None => Offer::default(),
        },
        AiSource::Known { program } => match Program::by_id(program) {
            Some(program) if !program.lists_models() => {
                let aliases = task_text::claude_aliases().into_iter();
                listed(
                    program,
                    aliases.map(|(id, name, group)| {
                        (id.into(), name.into(), String::new(), group.into())
                    }),
                )
            }
            Some(program) => listed(
                program,
                (program.common_models().iter())
                    .map(|id| (id.to_string(), String::new(), String::new(), String::new())),
            ),
            None => Offer::default(),
        },
    }
}

impl Offer {
    /// 照它算思考深度、速度的那个模型：选着的；选「默认」的是程序默认的。填的是列表外的没有。
    fn model(&self, id: &str) -> Option<&Model> {
        match id {
            "" => self.models.iter().find(|model| model.default),
            id => self.models.iter().find(|model| model.id == id),
        }
    }

    fn efforts(&self, id: &str) -> &[String] {
        match self.model(id) {
            Some(model) => &model.efforts,
            None if self.needs && id.is_empty() => &[],
            None => &self.efforts,
        }
    }

    fn tiers(&self, id: &str) -> &[Tier] {
        let first = || self.models.first().filter(|_| id.is_empty());
        (self.model(id).or_else(first)).map_or(&[], |model| &model.tiers)
    }
}

/// 各档从快到深的先后；不认得的没有。
fn depth(level: &str) -> Option<usize> {
    let order = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    order.iter().position(|one| *one == level)
}

/// `wanted` 这一档没有时退到哪一档：不比它深的里面最深的，没有就用最浅的。
fn nearest(levels: &[String], wanted: &str) -> String {
    if levels.iter().any(|level| level == wanted) {
        return wanted.to_string();
    }
    let below = depth(wanted).and_then(|wanted| {
        (levels.iter()).rfind(|level| depth(level).is_some_and(|one| one <= wanted))
    });
    below.or(levels.first()).cloned().unwrap_or_default()
}

/// 换了一家、换了模型、读到了新的列表以后：没有的模型回到「默认」，思考深度、速度退到有的一档。
pub fn settle(source: &AiSource, rule: &AiRule, now: &AiNow) -> AiNow {
    let offer = offer(source);
    if !offer.any {
        return AiNow {
            seat: now.seat.clone(),
            ..AiNow::default()
        };
    }
    let mut now = now.clone();
    // 程序自己报的「默认」（Claude Code）和头一行是同一个
    if rule.usual && now.model == "default" {
        now.model = String::new();
    }
    let there = offer.models.iter().any(|model| model.id == now.model);
    // 列表还没读到的不动它：读到以后再说
    if !now.model.is_empty() && !there && !rule.custom && !offer.models.is_empty() {
        now.model = String::new();
    }
    if now.model.is_empty() && !rule.usual {
        let usual = offer.model("").or(offer.models.first());
        now.model = usual.map_or(String::new(), |model| model.id.clone());
    }
    if !now.effort.is_empty() && !offer.models.is_empty() {
        now.effort = nearest(offer.efforts(&now.model), &now.effort);
    }
    let known = |tier: &str| {
        tier == TIER_STANDARD || offer.tiers(&now.model).iter().any(|one| one.id == tier)
    };
    if !now.tier.is_empty() && !offer.models.is_empty() && !known(&now.tier) {
        now.tier = String::new();
    }
    now
}

/// 搜索框里的字对得上：每个词都出现在编号、名字或说明里。
pub fn hit(query: &str, id: &str, name: &str, detail: &str) -> bool {
    let text = format!("{id} {name} {detail}").to_lowercase();
    (query.to_lowercase().split_whitespace()).all(|word| text.contains(word))
}

/// 各节列什么。`now` 要先过 [`settle`]；`query` 是搜索框里的字。
pub fn look(source: &AiSource, rule: &AiRule, now: &AiNow, query: &str) -> AiLook {
    let offer = offer(source);
    if !offer.any {
        return AiLook::default();
    }
    let rows = rows(&offer, rule, &now.model);
    let search = rule.custom || rows.len() > SEARCH_FROM;
    let query = if search { query.trim() } else { "" };
    let name = match now.model.as_str() {
        "" => tr("默认模型").to_string(),
        id => (rows.iter().find(|row| row.id == id)).map_or(id.into(), |row| row.name.clone()),
    };
    let exact = rows.iter().any(|row| row.id == query);
    let custom = match rule.custom && !query.is_empty() && !exact {
        true => tf!("使用「{model}」", model = query),
        false => String::new(),
    };
    let rows: Vec<AiRow> = (rows.into_iter())
        .filter(|row| hit(query, &row.id, &row.name, &row.detail))
        .collect();
    let efforts = offer.efforts(&now.model);
    let effort = match now.effort.as_str() {
        "" if rule.effort.is_empty() || efforts.is_empty() => String::new(),
        "" => nearest(efforts, &rule.effort),
        effort => effort.to_string(),
    };
    let deep = !efforts.is_empty();
    let tiers = tiers(&offer, &now.model);
    let tier = match now.tier.as_str() {
        "" if (tiers.iter()).any(|row| row.usable && row.id == offer.tier) => offer.tier.clone(),
        "" => TIER_STANDARD.to_string(),
        tier => tier.to_string(),
    };
    let fast = (tiers.iter())
        .find(|row| row.id == tier && row.id != TIER_STANDARD)
        .map_or(String::new(), |row| row.name.clone());
    AiLook {
        models: true,
        search,
        search_hint: match rule.custom {
            true => tr("搜索，或输入模型名称").into(),
            false => tr("搜索模型").into(),
        },
        empty: match (rows.is_empty() && custom.is_empty(), query.is_empty()) {
            (false, _) => String::new(),
            (true, true) => tr("无模型可选").into(),
            (true, false) => tr("没有匹配的模型").into(),
        },
        rows,
        custom,
        effort_at: (efforts.iter().position(|one| *one == effort)).map_or(-1, |at| at as i32),
        efforts: (efforts.iter())
            .map(|level| AiLevel {
                id: level.clone(),
                name: task_text::effort(level),
            })
            .collect(),
        effort: match offer.model(&now.model) {
            _ if deep => task_text::effort(&effort),
            _ if !offer.note.is_empty() => offer.note.clone(),
            Some(model) if !model.fixed.is_empty() => task_text::effort(&model.fixed),
            None if offer.needs && now.model.is_empty() => tr("请先选择模型").into(),
            _ => tr("此模型不支持").into(),
        },
        effort_back: deep && rule.effort.is_empty() && !now.effort.is_empty(),
        short: match deep && !effort.is_empty() {
            true => format!("{name} · {}", task_text::effort(&effort)),
            false => name,
        },
        tiers,
        tier,
        fast,
    }
}

fn rows(offer: &Offer, rule: &AiRule, picked: &str) -> Vec<AiRow> {
    // 程序自己也报一个叫「默认」的（Claude Code）：和头一行是同一个
    let own = |model: &&Model| rule.usual && model.id == "default";
    let mut rows = Vec::new();
    if rule.usual {
        rows.push(AiRow {
            name: tr("默认").into(),
            detail: match offer.model("") {
                Some(model) if own(&model) => model.detail.clone(),
                Some(model) => model.name.clone(),
                None => tr("按程序设置").into(),
            },
            ..AiRow::default()
        });
    }
    let there = offer.models.iter().any(|model| model.id == picked);
    if !picked.is_empty() && !there {
        rows.push(AiRow {
            id: picked.into(),
            name: picked.into(),
            detail: match rule.custom {
                true => tr("自行填写").into(),
                false => String::new(),
            },
            ..AiRow::default()
        });
    }
    rows.extend(
        (offer.models.iter())
            .filter(|model| !own(model))
            .map(|model| AiRow {
                id: model.id.clone(),
                name: model.name.clone(),
                detail: model.detail.clone(),
                group: model.group.clone(),
                on: false,
            }),
    );
    for row in &mut rows {
        row.on = row.id == picked;
    }
    rows
}

/// 速度一节：标准在前，这一家各模型的速度档合在一起，换模型时高度不变；这个模型没有的灰着。
fn tiers(offer: &Offer, model: &str) -> Vec<TierRow> {
    let mut all: Vec<&Tier> = Vec::new();
    for tier in offer.models.iter().flat_map(|model| &model.tiers) {
        if !all.iter().any(|seen| seen.id == tier.id) {
            all.push(tier);
        }
    }
    if all.is_empty() {
        return Vec::new();
    }
    let own = offer.tiers(model);
    let standard = Tier {
        id: TIER_STANDARD.into(),
        ..Tier::default()
    };
    let row = |tier: &Tier, usable: bool| TierRow {
        id: tier.id.clone(),
        name: tier_label(&tier.id, &tier.name),
        detail: match usable {
            true => tier_detail(tier, offer.live),
            false => tr("当前模型不支持此速度。").into(),
        },
        usable,
    };
    std::iter::once(row(&standard, true))
        .chain(
            (all.into_iter()).map(|tier| match own.iter().find(|one| one.id == tier.id) {
                Some(mine) => row(mine, true),
                None => row(tier, false),
            }),
        )
        .collect()
}

/// 各家上次选的，照 [`AiSeat::id`] 记。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AiKept(pub BTreeMap<String, AiNow>);

impl AiKept {
    /// 从 `now` 换到 `seat`：记下现在的，拿出那一家上次选的。
    pub fn turn(&mut self, now: &AiNow, seat: &str) -> AiNow {
        self.0.insert(now.seat.clone(), now.clone());
        AiNow {
            seat: seat.to_string(),
            ..self.0.get(seat).cloned().unwrap_or_default()
        }
    }
}

fn tip(name: &str, used: Option<u8>) -> String {
    match used {
        Some(used) => tf!("{name} · 本周额度已用 {used}%", name, used),
        None => name.to_string(),
    }
}

/// 图标用程序的：同一家的几个预设看得出是一家；预设挑过颜色的照它。认不出程序的用预设自己的。
fn mark(program: Option<Program>, icon: &str, hue: Option<usize>) -> (String, String) {
    let icon = (program.and_then(|program| program.logo)).unwrap_or(match icon {
        "" => "bot",
        icon => icon,
    });
    (icon.to_string(), icon_color(icon, hue))
}

/// 新建会话、定时任务、对话的转交列的：`presets` 照先后，筛过的。`used`：这个预设本周额度用了百分之几。
/// `shell`：最后加一个只开终端的。
pub fn seats(
    presets: &[Preset],
    used: impl Fn(&Preset) -> Option<u8>,
    chat: bool,
    shell: bool,
) -> Vec<AiSeat> {
    let one = |preset: &Preset| {
        let program = preset.program();
        let (icon, color) = mark(program, &preset.icon, preset.hue);
        let name = preset.shown_name(chat);
        AiSeat {
            id: preset.id.clone(),
            program: program.map_or(String::new(), |program| program.id.into()),
            tip: tip(&name, used(preset)),
            name,
            icon,
            color,
            command: preset.run(),
            why: String::new(),
        }
    };
    let shell = shell.then(|| AiSeat {
        name: tr("终端").into(),
        tip: tr("终端").into(),
        icon: "terminal".into(),
        color: icon_color("terminal", None),
        ..AiSeat::default()
    });
    presets.iter().map(one).chain(shell).collect()
}

/// 写提交说明、整理记忆列的。`used` 照预设的编号问。
pub fn oneshot_seats(setting: &Setting, used: impl Fn(&str) -> Option<u8>) -> Vec<AiSeat> {
    (setting.programs.iter())
        .map(|one| {
            let program = Program::by_id(&one.program);
            let (icon, color) = mark(program, &one.icon, one.hue);
            // 以前的主机不报名字
            let name = match one.name.as_str() {
                "" => program.map_or(one.program.as_str(), |program| program.name),
                name => name,
            };
            AiSeat {
                id: seat_id(&one.preset, &one.program),
                program: one.program.clone(),
                name: name.to_string(),
                icon,
                color,
                command: one.command.clone(),
                tip: tip(name, used(&one.preset)),
                why: match one.installed {
                    true => one.why.clone(),
                    false => tr("未安装").into(),
                },
            }
        })
        .collect()
}

/// 对话里第一排列的，和这个会话自己是其中哪一个。`presets`：能接手的（开得成对话、显示着的）；`started`：开它的预设
/// 的名字、命令。照它认不出是哪个预设的（手动运行的），自己那一个排在最前面。
pub fn talk_seats(
    presets: &[Preset],
    started: Option<(&str, &str)>,
    program: Program,
    used: impl Fn(&Preset) -> Option<u8>,
) -> (Vec<AiSeat>, String) {
    let mut seats = seats(presets, used, true, false);
    let own = started
        .and_then(|(name, command)| fr_core::preset::started_with(presets, name, command))
        .map(|(id, ..)| id)
        .filter(|id| (seats.iter()).any(|seat| seat.id == *id && seat.program == program.id));
    let id = own.unwrap_or_else(|| {
        let (icon, color) = mark(Some(program), "", None);
        let id = seat_id("", program.id);
        seats.insert(
            0,
            AiSeat {
                id: id.clone(),
                program: program.id.into(),
                name: program.label().into(),
                tip: program.label().into(),
                icon,
                color,
                ..AiSeat::default()
            },
        );
        id
    });
    (seats, id)
}

fn seat_id(preset: &str, program: &str) -> String {
    match preset {
        "" => format!("{BARE}{program}"),
        preset => preset.to_string(),
    }
}

/// [`AiSeat::id`] 里的预设编号；不是预设的是空的。
pub fn preset_of(seat: &str) -> &str {
    if seat.starts_with(BARE) { "" } else { seat }
}

/// 主机存着的 → 选着的。对不上列着的哪一个（程序卸了、停用了）是空的。
pub fn oneshot_now(setting: &Setting, choice: Option<&Choice>) -> AiNow {
    let Some((choice, seat)) = choice.and_then(|one| Some((one, setting.seat(one)?))) else {
        return AiNow::default();
    };
    AiNow {
        seat: seat_id(&seat.preset, &seat.program),
        model: choice.model.clone(),
        effort: choice.effort.clone(),
        tier: choice.tier.clone(),
    }
}

/// 选着的 → 交给主机的。
pub fn oneshot_choice(setting: &Setting, now: &AiNow) -> Choice {
    let seat = (setting.programs.iter()).find(|one| seat_id(&one.preset, &one.program) == now.seat);
    seat.map_or(Choice::default(), |seat| Choice {
        program: seat.program.clone(),
        preset: seat.preset.clone(),
        model: now.model.clone(),
        effort: now.effort.clone(),
        tier: now.tier.clone(),
    })
}

/// 还没读到有哪些模型时写的：「Codex · gpt-6.2-sol · 低」。
pub fn choice_text(setting: Option<&Setting>, choice: &Choice) -> String {
    let seat = setting.and_then(|setting| setting.seat(choice));
    choice_line(seat.map_or("", |seat| seat.name.as_str()), choice)
}

/// 同 [`choice_text`]，`name` 是那个预设的名称；不知道的空着，写程序的。
pub fn choice_line(name: &str, choice: &Choice) -> String {
    let name = match name {
        "" => Program::by_id(&choice.program).map_or(choice.program.as_str(), |one| one.name),
        name => name,
    };
    let effort = match choice.effort.as_str() {
        "" => String::new(),
        effort => task_text::effort(effort),
    };
    let parts = [name, &choice.model, &effort];
    let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

// ---------- 选项目 ----------

/// [`SpaceView::key`]：不在任何一组里
pub const LOOSE: &str = "-";

/// 能选的一个项目。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PickItem {
    pub id: String,
    pub name: String,
    /// 右边小字：目录、几条记忆
    pub note: String,
    /// 在哪几组里（项目、主机的编号）
    pub groups: Vec<String>,
    /// 收在哪一个（编号）下面：那一个展开着、或者搜到了才列；空的总列着
    pub under: String,
    /// 搜出来时右边小字换成它（收着的多写一个在哪）；空的照 [`Self::note`]
    pub found: String,
    /// 不写出来、也搜得到的字
    pub words: String,
}

/// 上面那一排：全部、`named` 里不空的（编号、名字）、「未加入工作区」。一组都没有的不分组，是空的。
pub fn groups(named: &[(String, String)], items: &[PickItem]) -> Vec<SpaceView> {
    let count = |key: &str| {
        let inside = |item: &&PickItem| match key {
            "" => true,
            LOOSE => item.groups.is_empty(),
            key => item.groups.iter().any(|one| one == key),
        };
        items.iter().filter(inside).count() as u32
    };
    let one = |key: &str, name: &str| SpaceView {
        key: key.to_string(),
        name: name.to_string(),
        count: count(key),
    };
    let mine: Vec<SpaceView> = (named.iter())
        .map(|(key, name)| one(key, name))
        .filter(|group| group.count > 0)
        .collect();
    if mine.is_empty() {
        return mine;
    }
    let loose = one(LOOSE, tr("未加入工作区"));
    (std::iter::once(one("", tr("全部"))).chain(mine))
        .chain((loose.count > 0).then_some(loose))
        .collect()
}

/// 组 `group` 里搜得到 `query` 的，是第几个。没打字时收着的（[`PickItem::under`]）只列展开着的那一个（`open`）下面的。
pub fn shown(items: &[PickItem], group: &str, query: &str, open: &str) -> Vec<u32> {
    let inside = |item: &PickItem| match group {
        "" => true,
        LOOSE => item.groups.is_empty(),
        key => item.groups.iter().any(|one| one == key),
    };
    let out = |item: &PickItem| item.under.is_empty() || item.under == open;
    (items.iter().enumerate())
        .filter(|(_, item)| inside(item) && (!query.trim().is_empty() || out(item)))
        .filter(|(_, item)| hit(query, &item.name, &item.words, &item.note))
        .map(|(at, _)| at as u32)
        .collect()
}

/// 选项目的部件要的：上面那一排、全部项目。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PickOffer {
    pub tabs: Vec<SpaceView>,
    pub items: Vec<PickItem>,
}

impl PickOffer {
    fn new(board: &Board, items: Vec<PickItem>) -> PickOffer {
        let named: Vec<(String, String)> = (board.store().workspaces.iter())
            .map(|ws| (ws.id.clone(), ws.name.clone()))
            .collect();
        PickOffer {
            tabs: groups(&named, &items),
            items,
        }
    }
}

/// 主机的仓库列表，按工作区分；编号是目录。
pub fn repos(board: &Board) -> PickOffer {
    let items = (board.repo_views().into_iter())
        .filter(|repo| repo.listed)
        .map(|repo| PickItem {
            name: repo.name,
            note: repo.path.clone(),
            id: repo.path,
            groups: known(repo.spaces),
            ..PickItem::default()
        });
    PickOffer::new(board, items.collect())
}

fn known(spaces: Vec<String>) -> Vec<String> {
    spaces.into_iter().filter(|key| key != LOOSE).collect()
}

/// 目录在哪几个工作区。
fn spaces(board: &Board) -> impl Fn(&str) -> Vec<String> {
    let repos = board.repo_views();
    move |dir| {
        let repo = (repos.iter()).find(|repo| !dir.is_empty() && board.same(&repo.path, dir));
        known(repo.map_or(Vec::new(), |repo| repo.spaces.clone()))
    }
}

/// 记忆的使用范围选的项目（[`crate::memory::choices`]），按工作区分。
pub fn memories(board: &Board, shelf: &memory::Shelf) -> PickOffer {
    let items = crate::memory::choices(shelf, spaces(board));
    match crate::memory::hosts(shelf) {
        hosts if hosts.is_empty() => PickOffer::new(board, items),
        hosts => PickOffer {
            tabs: groups(&hosts, &items),
            items,
        },
    }
}

/// 使用范围选的项目（[`crate::mcp::range`] 列的那些），按工作区分；编号是项目的键。
pub fn projects(board: &Board, shelf: &mcp::Board, chosen: &[String]) -> PickOffer {
    let spaces = spaces(board);
    let listed = crate::mcp::range(shelf, Some(chosen)).projects.into_iter();
    let items = listed.map(|one| PickItem {
        groups: spaces(&one.dir),
        id: one.key,
        name: one.name,
        note: one.dir,
        ..PickItem::default()
    });
    PickOffer::new(board, items.collect())
}

/// 「全选」那一行：只管筛出来的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PickTally {
    pub on: u32,
    pub total: u32,
}

pub fn tally(items: &[PickItem], shown: &[u32], chosen: &[String]) -> PickTally {
    let on = |at: &&u32| (items.get(**at as usize)).is_some_and(|one| chosen.contains(&one.id));
    PickTally {
        on: shown.iter().filter(on).count() as u32,
        total: shown.len() as u32,
    }
}

/// 点「全选」：筛出来的都选着就都去掉，不然都选上；没筛出来的不动。
pub fn flip_all(items: &[PickItem], shown: &[u32], chosen: &[String]) -> Vec<String> {
    let listed = || shown.iter().filter_map(|at| items.get(*at as usize));
    let tally = tally(items, shown, chosen);
    let mut chosen = chosen.to_vec();
    match tally.total > 0 && tally.on == tally.total {
        true => chosen.retain(|id| !listed().any(|item| item.id == *id)),
        false => {
            for item in listed() {
                if !chosen.contains(&item.id) {
                    chosen.push(item.id.clone());
                }
            }
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use fr_core::agent::Model;
    use fr_core::oneshot::Able;
    use fr_core::tasks::ModelInfo;

    use super::*;

    fn model(id: &str, efforts: &[&str], fast: bool) -> Model {
        Model {
            id: id.into(),
            efforts: efforts.iter().map(|one| one.to_string()).collect(),
            tiers: match fast {
                true => vec![Tier {
                    id: "priority".into(),
                    ..Tier::default()
                }],
                false => Vec::new(),
            },
            ..Model::default()
        }
    }

    fn caps(models: Vec<Model>) -> AiSource {
        AiSource::Caps {
            caps: Box::new(Caps {
                models,
                ..Caps::default()
            }),
            live: false,
        }
    }

    fn codex() -> AiSource {
        let all = ["low", "medium", "high", "xhigh"];
        let mut usual = model("sol", &all, true);
        usual.default = true;
        caps(vec![
            usual,
            model("luna", &all[..2], false),
            model("mini", &[], false),
        ])
    }

    fn now(model: &str, effort: &str, tier: &str) -> AiNow {
        AiNow {
            seat: "codex".into(),
            model: model.into(),
            effort: effort.into(),
            tier: tier.into(),
        }
    }

    fn usual() -> AiRule {
        AiRule {
            usual: true,
            ..AiRule::default()
        }
    }

    #[test]
    fn 换模型以后退到有的一档() {
        let turn = |now: &AiNow| {
            let now = settle(&codex(), &usual(), now);
            (now.model, now.effort, now.tier)
        };
        let own = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(
            turn(&now("luna", "xhigh", "priority")),
            own("luna", "medium", "")
        );
        assert_eq!(
            turn(&now("sol", "max", "priority")),
            own("sol", "xhigh", "priority")
        );
        assert_eq!(turn(&now("mini", "high", "")), own("mini", "", ""));
        // 「默认」照程序默认的那个模型算
        assert_eq!(
            turn(&now("", "xhigh", "priority")),
            own("", "xhigh", "priority")
        );
        // 没有的模型回到「默认」；还没读到列表的不动
        assert_eq!(turn(&now("gone", "low", "")), own("", "low", ""));
        let kept = settle(
            &caps(Vec::new()),
            &usual(),
            &now("gone", "high", "priority"),
        );
        assert_eq!(kept, now("gone", "high", "priority"));
        // 正开着的对话没有「默认」：是程序默认的那个
        let live = settle(&codex(), &AiRule::default(), &now("", "", ""));
        assert_eq!(live.model, "sol");
        // 以前选过程序自己报的「默认」：就是头一行
        let own = caps(vec![model("default", &["low"], false)]);
        assert_eq!(settle(&own, &usual(), &now("default", "", "")).model, "");
        let live = settle(&own, &AiRule::default(), &now("default", "", ""));
        assert_eq!(live.model, "default");
        // 比最浅的还浅：用最浅的
        assert_eq!(nearest(&["medium".into(), "high".into()], "low"), "medium");
        assert_eq!(nearest(&["on".into()], "low"), "on");
    }

    #[test]
    fn 弹层和按钮() {
        let look = |now: &AiNow, rule: &AiRule| super::look(&codex(), rule, now, "");
        let one = look(&now("sol", "low", "priority"), &usual());
        let names: Vec<&str> = one.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["默认", "sol", "luna", "mini"]);
        assert_eq!((one.rows[0].detail.as_str(), one.rows[1].on), ("sol", true));
        assert_eq!(
            (one.effort_at, one.effort.as_str(), one.effort_back),
            (0, "低", true)
        );
        assert_eq!(one.full("Codex 团队"), "Codex 团队 · sol · 低 · 快速");
        assert_eq!(
            (one.short.as_str(), one.fast.as_str()),
            ("sol · 低", "快速")
        );
        assert!(!one.search && one.empty.is_empty());
        // 没选过的：「默认」，不在刻度上
        let one = look(&now("", "", ""), &usual());
        assert_eq!(
            (one.effort_at, one.effort.as_str(), one.effort_back),
            (-1, "默认", false)
        );
        assert_eq!(
            (one.short.as_str(), one.tier.as_str()),
            ("默认模型", TIER_STANDARD)
        );
        // 写提交说明：没选的是低，没有「默认」可回
        let one = look(&now("sol", "", ""), &AiRule::oneshot());
        assert_eq!(
            (one.effort_at, one.effort.as_str(), one.effort_back),
            (0, "低", false)
        );
        assert_eq!(one.short, "sol · 低");
        // 这个模型没有的：速度灰着，思考深度写明
        let one = look(&now("mini", "", ""), &usual());
        assert_eq!(
            (one.effort.as_str(), one.efforts.len()),
            ("此模型不支持", 0)
        );
        let usable: Vec<bool> = one.tiers.iter().map(|row| row.usable).collect();
        assert_eq!(usable, [true, false]);
        // 只开终端的什么都没有
        assert_eq!(
            super::look(&AiSource::None, &usual(), &now("", "", ""), ""),
            AiLook::default()
        );
    }

    #[test]
    fn 程序设置里是快速的_没选时按它写() {
        let AiSource::Caps { mut caps, live } = codex() else {
            unreachable!()
        };
        caps.tier = "priority".into();
        let source = AiSource::Caps { caps, live };
        let look = |model: &str, tier: &str| {
            let look = super::look(&source, &usual(), &now(model, "", tier), "");
            (look.tier, look.fast)
        };
        assert_eq!(look("sol", ""), ("priority".into(), "快速".into()));
        assert_eq!(
            look("sol", TIER_STANDARD),
            (TIER_STANDARD.into(), String::new())
        );
        assert_eq!(look("mini", ""), (TIER_STANDARD.into(), String::new()));
    }

    #[test]
    fn 搜索和自己填() {
        let list = ModelList {
            models: (0..20)
                .map(|n| ModelInfo {
                    id: format!("openai/gpt-{n}"),
                    name: format!("GPT {n}"),
                })
                .collect(),
            ..ModelList::default()
        };
        let source = AiSource::List {
            program: "opencode".into(),
            list,
        };
        let rule = AiRule {
            custom: true,
            ..usual()
        };
        let look = |query: &str| super::look(&source, &rule, &now("my/own", "", ""), query);
        let one = look("");
        assert!(one.search && one.rows.len() == 22 && one.custom.is_empty());
        assert_eq!(
            (one.rows[1].name.as_str(), one.rows[1].on),
            ("my/own", true)
        );
        assert_eq!(one.rows[1].detail, "自行填写");
        let one = look("gpt 19");
        assert_eq!((one.rows.len(), one.custom.as_str()), (1, "使用「gpt 19」"));
        assert!(look("openai/gpt-3").custom.is_empty());
        let one = look("没有的");
        assert!(one.rows.is_empty() && one.empty.is_empty() && !one.custom.is_empty());
        // 不能自己填的：没有匹配
        let one = super::look(&source, &usual(), &now("", "", ""), "没有的");
        assert_eq!(
            (one.custom.as_str(), one.empty.as_str()),
            ("", "没有匹配的模型")
        );
        // 能填列表外的：不回到「默认」
        assert_eq!(
            settle(&source, &rule, &now("my/own", "", "")).model,
            "my/own"
        );
    }

    #[test]
    fn 没有列表的程序列内置的() {
        let source = AiSource::Known {
            program: "claude".into(),
        };
        let one = look(&source, &usual(), &now("opus", "high", ""), "");
        assert_eq!(
            (one.rows[1].id.as_str(), one.rows[1].group.as_str()),
            ("fable", "最新版别名")
        );
        assert_eq!(one.rows[0].detail, "按程序设置");
        assert_eq!((one.short.as_str(), one.tiers.len()), ("Opus · 高", 0));
    }

    #[test]
    fn 思考深度写在模型名里的_要先选模型的() {
        let list = |program: &str, ids: &[&str]| AiSource::List {
            program: program.into(),
            list: ModelList {
                models: (ids.iter())
                    .map(|id| ModelInfo {
                        id: id.to_string(),
                        name: String::new(),
                    })
                    .collect(),
                ..ModelList::default()
            },
        };
        let effort = |source: &AiSource, model: &str| {
            let look = look(source, &usual(), &now(model, "", ""), "");
            (look.effort, look.efforts.len())
        };
        let opencode = list("opencode", &["openai/sol"]);
        assert_eq!(effort(&opencode, ""), ("请先选择模型".into(), 0));
        assert!(effort(&opencode, "openai/sol").1 > 0 && effort(&opencode, "my/own").1 > 0);
        let kept = settle(&opencode, &usual(), &now("", "high", ""));
        assert_eq!(kept.effort, "", "没选模型时带不上");
        let agy = list("agy", &["gemini-4-neon-medium", "gemini-4-neon"]);
        assert_eq!(effort(&agy, "gemini-4-neon-medium"), ("中".into(), 0));
        assert!(effort(&agy, "gemini-4-neon").1 > 0);
    }

    #[test]
    fn 对话的第一排认得自己是哪个预设() {
        let presets = fr_core::preset::resolved("", &fr_core::store::Store::default());
        let presets: Vec<Preset> = (presets.into_iter())
            .filter(|preset| ["claude", "codex"].contains(&preset.id.as_str()))
            .collect();
        let of = |started, program| {
            let (seats, own) = talk_seats(&presets, started, program, |_| None);
            let ids: Vec<String> = seats.into_iter().map(|seat| seat.id).collect();
            (ids, own)
        };
        let own = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let claude = Some(("Claude Code", "claude --model opus"));
        assert_eq!(
            of(claude, Program::CLAUDE),
            (own(&["claude", "codex"]), "claude".into())
        );
        // 手动运行的、终端里换了别的程序的：不是哪个预设
        let bare = (own(&["@codex", "claude", "codex"]), "@codex".to_string());
        assert_eq!(of(None, Program::CODEX), bare);
        assert_eq!(of(claude, Program::CODEX), bare);
    }

    #[test]
    fn 使用范围的项目照工作区分() {
        use fr_core::store::{Op, RepoRef, Store};
        let mut store = Store::default();
        let made = [
            Op::AddWorkspace {
                id: "w1".into(),
                name: "前端".into(),
            },
            Op::AddToWorkspace {
                id: "w1".into(),
                repo: RepoRef::local("D:/src/web"),
            },
            Op::AddToWorkspace {
                id: "w1".into(),
                repo: RepoRef::local("D:/src/notes"),
            },
        ];
        store.apply(&made, false).unwrap();
        store.repos = vec![
            "D:/src/web".into(),
            "D:/src/notes".into(),
            "D:/x/api".into(),
        ];
        let mut board = Board::new(true);
        board.set_store(store);
        let project = |name: &str, dir: &str| mcp::Project {
            key: format!("k-{name}"),
            name: name.into(),
            dir: dir.into(),
            ..mcp::Project::default()
        };
        let shelf = mcp::Board {
            projects: vec![
                project("web", "D:\\src\\web"),
                project("notes", "D:/src/notes"),
                project("api", "D:/x/api"),
            ],
            ..mcp::Board::default()
        };
        let offer = projects(&board, &shelf, &["k-away".into()]);
        let tabs: Vec<(&str, u32)> = (offer.tabs.iter())
            .map(|one| (one.key.as_str(), one.count))
            .collect();
        assert_eq!(tabs[..2], [("", 4), ("w1", 2)]);
        assert_eq!(tabs.last(), Some(&(LOOSE, 2)));
        let ids: Vec<&str> = offer.items.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, ["k-web", "k-notes", "k-api", "k-away"]);
        let offer = repos(&board);
        assert_eq!((offer.items.len(), offer.items[0].groups.len()), (3, 1));
        let shelf = memory::Shelf {
            projects: vec![memory::Place {
                key: "p1".into(),
                dir: "d:/src/web".into(),
                count: 2,
                ..memory::Place::default()
            }],
            ..memory::Shelf::default()
        };
        let one = &memories(&board, &shelf).items[0];
        assert_eq!((&*one.id, &*one.groups[0]), ("p1", "w1"));
    }

    #[test]
    fn 各家记着上次选的() {
        let mut kept = AiKept::default();
        let codex = now("sol", "high", "priority");
        let claude = kept.turn(&codex, "claude");
        assert_eq!(
            claude,
            AiNow {
                seat: "claude".into(),
                ..AiNow::default()
            }
        );
        assert_eq!(kept.turn(&claude, "codex"), codex);
    }

    #[test]
    fn 写提交说明列各个预设() {
        let able = |program: &str, preset: &str, name: &str, why: &str| Able {
            program: program.into(),
            preset: preset.into(),
            name: name.into(),
            installed: why != "未安装",
            why: why.replace("未安装", ""),
            ..Able::default()
        };
        let setting = Setting {
            programs: vec![
                able("claude", "claude", "Claude Code", ""),
                able("claude", "custom-1", "Claude 工作", ""),
                able("agy", "agy", "Antigravity", "Antigravity 不支持一次性问答"),
                able("codex", "", "Codex", "未安装"),
            ],
            ..Setting::default()
        };
        let seats = oneshot_seats(&setting, |id| (id == "custom-1").then_some(21));
        let ids: Vec<&str> = seats.iter().map(|seat| seat.id.as_str()).collect();
        assert_eq!(ids, ["claude", "custom-1", "agy", "@codex"]);
        assert_eq!(seats[1].tip, "Claude 工作 · 本周额度已用 21%");
        assert_eq!(
            (seats[0].icon.as_str(), seats[1].icon.as_str()),
            ("claude-code", "claude-code")
        );
        assert_eq!(
            (seats[0].why.as_str(), seats[3].why.as_str()),
            ("", "未安装")
        );
        assert!(!seats[2].why.is_empty());
        // 存着的和选着的互相换；以前存的没有预设
        let old = Choice {
            program: "claude".into(),
            model: "haiku".into(),
            ..Choice::default()
        };
        let now = oneshot_now(&setting, Some(&old));
        assert_eq!((now.seat.as_str(), now.model.as_str()), ("claude", "haiku"));
        let work = oneshot_choice(
            &setting,
            &AiNow {
                seat: "custom-1".into(),
                ..now
            },
        );
        assert_eq!(
            (work.program.as_str(), work.preset.as_str()),
            ("claude", "custom-1")
        );
        assert_eq!(choice_text(Some(&setting), &work), "Claude 工作 · haiku");
        assert_eq!(oneshot_now(&setting, None), AiNow::default());
        assert_eq!(
            oneshot_choice(
                &setting,
                &AiNow {
                    seat: "@codex".into(),
                    ..AiNow::default()
                }
            )
            .program,
            "codex"
        );
    }

    fn items() -> Vec<PickItem> {
        let item = |id: &str, groups: &[&str]| PickItem {
            id: id.into(),
            name: id.into(),
            note: format!("D:/work/{id}"),
            groups: groups.iter().map(|one| one.to_string()).collect(),
            ..PickItem::default()
        };
        vec![
            item("web", &["a"]),
            item("api", &["a", "b"]),
            item("notes", &[]),
        ]
    }

    #[test]
    fn 项目分组_筛选_全选只管筛出来的() {
        let named = |keys: &[&str]| -> Vec<(String, String)> {
            keys.iter()
                .map(|key| (key.to_string(), format!("组 {key}")))
                .collect()
        };
        let items = items();
        let tabs = groups(&named(&["a", "b", "空的"]), &items);
        let tabs: Vec<(&str, u32)> = tabs
            .iter()
            .map(|one| (one.key.as_str(), one.count))
            .collect();
        assert_eq!(tabs, [("", 3), ("a", 2), ("b", 1), (LOOSE, 1)]);
        assert!(groups(&named(&["空的"]), &items).is_empty());
        assert_eq!(shown(&items, "a", "", ""), [0, 1]);
        assert_eq!(shown(&items, "", "work no", ""), [2]);
        assert_eq!(shown(&items, LOOSE, "", ""), [2]);

        let own = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let list = shown(&items, "a", "", "");
        let chosen = own(&["notes", "web"]);
        assert_eq!(tally(&items, &list, &chosen), PickTally { on: 1, total: 2 });
        let all = flip_all(&items, &list, &chosen);
        assert_eq!(all, own(&["notes", "web", "api"]));
        assert_eq!(flip_all(&items, &list, &all), own(&["notes"]));
        assert_eq!(flip_all(&items, &[], &chosen), chosen);
    }
}
