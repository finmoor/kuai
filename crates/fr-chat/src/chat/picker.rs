//! 对话页、新建会话页共用的弹层零件：输入框底下点开弹层的按钮（第六版 `.ctlb`）、分栏的标题和行、
//! 模型的搜索框、模式、思考深度和速度档的说法、各家的图标。

use std::rc::Rc;

use fr_core::agent::{Agent, Model, TIER_STANDARD, Tier};
use fr_core::i18n::{tr, tr_key, trc};
use fr_ui::{fonts, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub use fr_ui::ui::SEARCH_FROM;

/// 搜索框里的字对得上这个模型：每个词都出现在编号、名字或说明里（不分大小写）。
pub fn model_hit(query: &str, id: &str, name: &str, detail: &str) -> bool {
    let text = format!("{id} {name} {detail}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// 模型列表最高多高：有搜索框时让出它的高度，弹层总高不变（窗口矮时弹层本就会盖住按钮）。
pub fn list_high(search: bool) -> Pixels {
    match search {
        true => px(330.),
        false => px(360.),
    }
}

/// 模型列表上面的搜索框（连上边距约 30 高，见 [`list_high`]）。
pub fn search_box(state: &Entity<InputState>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().px(px(6.)).pt(px(6.)).child(
        Input::new(state)
            .small()
            .cleanable(true)
            .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(muted)),
    )
}

/// 速度档写成字：标准、快速（Codex 的 `priority`、Claude 的 `fast`）、极速（`ultrafast`）；别的照
/// 程序给的名字。
pub(crate) fn tier_label(id: &str, name: &str) -> String {
    match id {
        "" | TIER_STANDARD => trc("速度", "标准").to_string(),
        "priority" | "fast" => trc("速度", "快速").to_string(),
        "ultrafast" => trc("速度", "极速").to_string(),
        _ if !name.is_empty() => name.to_string(),
        other => other.to_string(),
    }
}

/// 悬停时的说明：程序给了就用程序的（Codex 的是英文），Claude 的快速模式没给，照它的说法写。
pub(crate) fn tier_detail(tier: &Tier) -> String {
    match (tier.detail.is_empty(), tier.id.as_str()) {
        (false, _) => tier.detail.clone(),
        (true, "fast") => tr("同一模型，输出更快；按额外用量计费。").to_string(),
        _ => String::new(),
    }
}

/// 模型能选的速度档，最前面是标准；不能选的是空的。
pub fn tier_choices(model: &Model) -> Vec<Tier> {
    if model.tiers.is_empty() {
        return Vec::new();
    }
    let standard = Tier {
        id: TIER_STANDARD.to_string(),
        ..Default::default()
    };
    std::iter::once(standard)
        .chain(model.tiers.iter().cloned())
        .collect()
}

/// 速度一节的各行：这个程序所有模型的速度档合在一起，换模型时这一节高度不变、弹层不跳；这个模型
/// 没有的那档灰着（`false`）。程序的模型都没有速度档时是空的。
pub fn tier_rows(models: &[Model], model: Option<&Model>) -> Vec<(Tier, bool)> {
    let mut all: Vec<&Tier> = Vec::new();
    for tier in models.iter().flat_map(|model| &model.tiers) {
        if !all.iter().any(|seen| seen.id == tier.id) {
            all.push(tier);
        }
    }
    if all.is_empty() {
        return Vec::new();
    }
    let own = |id: &str| model.and_then(|model| model.tiers.iter().find(|tier| tier.id == id));
    let standard = Tier {
        id: TIER_STANDARD.to_string(),
        ..Default::default()
    };
    std::iter::once((standard, true))
        .chain(all.into_iter().map(|tier| match own(&tier.id) {
            Some(mine) => (mine.clone(), true),
            None => (tier.clone(), false),
        }))
        .collect()
}

/// 这个模型实际用的速度档：`wanted` 它有就是它，不然 `fallback`，都没有是标准。
pub fn tier_in(model: &Model, wanted: &str, fallback: &str) -> String {
    let has = |id: &&str| {
        !id.is_empty() && (*id == TIER_STANDARD || model.tiers.iter().any(|tier| tier.id == *id))
    };
    [wanted, fallback]
        .into_iter()
        .find(has)
        .unwrap_or(TIER_STANDARD)
        .to_string()
}

/// 选了一档速度（给的是编号）。
pub(crate) type PickTier = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// 思考深度一栏下面的「速度」（行见 [`tier_rows`]）：一行一档，悬停看说明；这个模型没有的灰着、
/// 点不了。`current` 空着（模型没有速度档）算标准。
pub fn tier_section(
    prefix: &'static str,
    choices: &[(Tier, bool)],
    current: &str,
    on_pick: PickTier,
    cx: &App,
) -> Div {
    let current = match current {
        "" => TIER_STANDARD,
        current => current,
    };
    let theme = cx.theme();
    let mut section = v_flex()
        .mt(px(6.))
        .pt(px(6.))
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .px(px(10.))
                .py(px(4.))
                .text_size(fonts::chat_px(12.))
                .text_color(ui::tones(cx).dim)
                .child(tr("速度")),
        );
    for (tier, usable) in choices {
        let (id, pick) = (tier.id.clone(), on_pick.clone());
        let detail = match usable {
            true => tier_detail(tier),
            false => tr("当前模型不支持此速度。").to_string(),
        };
        let on = tier.id == current;
        section = section.child(
            row(
                SharedString::from(format!("{prefix}-tier-{id}")),
                *usable,
                on,
                cx,
            )
            .child(tier_label(&tier.id, &tier.name))
            .when(on, |el| el.child(check(cx)))
            .when(!detail.is_empty(), |el| {
                el.tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
            })
            .when(*usable, |el| {
                el.on_click(move |_, window, cx| pick(id.clone(), window, cx))
            }),
        );
    }
    section
}

/// 按钮上模型名后面的闪电：不是标准速度时有。
pub fn tier_mark(tier: &str, cx: &App) -> Option<Icon> {
    (!tier.is_empty() && tier != TIER_STANDARD).then(|| {
        Icon::new(IconName::Zap)
            .size(px(13.))
            .text_color(cx.theme().muted_foreground)
    })
}

/// 输入框底下点开弹层的按钮：字和图标由外面给，悬停、点开时有底色。
#[derive(IntoElement)]
pub struct Trigger {
    id: ElementId,
    content: AnyElement,
    open: bool,
    /// 平时是次要文字的颜色（模式、上下文）
    muted: bool,
}

impl Trigger {
    pub fn new(id: impl Into<ElementId>, content: AnyElement) -> Self {
        Self {
            id: id.into(),
            content,
            open: false,
            muted: false,
        }
    }

    pub(crate) fn muted(mut self) -> Self {
        self.muted = true;
        self
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        h_flex()
            .id(self.id)
            .h(px(32.))
            .px(px(10.))
            .gap(px(7.))
            .rounded(px(9.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(fonts::chat_px(14.))
            .text_color(if self.muted && !self.open { muted } else { fg })
            .when(self.open, |el| el.bg(hover))
            .hover(|s| s.bg(hover).text_color(fg))
            .child(self.content)
    }
}

/// 分栏弹层里一栏的标题（第六版 `.colh`），右边可以带一行小字。
pub fn column_head(text: &'static str, small: Option<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .h(px(38.))
        .mx(px(12.))
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.border)
        .text_size(fonts::chat_px(13.))
        .text_color(theme.muted_foreground)
        .child(text)
        .children(small.map(|small| {
            div()
                .ml_auto()
                .min_w_0()
                .truncate()
                .text_size(fonts::chat_px(12.))
                .text_color(ui::tones(cx).dim)
                .child(small)
        }))
}

/// 弹层里的一行（第六版 `.prow`）。选中的（`picked`）铺主色的淡底、行尾带主色的勾（[`check`]），
/// 和悬停的灰底分得开。
pub fn row(id: impl Into<ElementId>, enabled: bool, picked: bool, cx: &App) -> Stateful<Div> {
    let tint = ui::pick_tint(cx);
    h_flex()
        .id(id)
        .w_full()
        .min_h(px(34.))
        .px(px(10.))
        .py(px(7.))
        .gap(px(8.))
        .rounded(px(8.))
        .text_size(fonts::chat_px(14.))
        .when(picked, |el| el.bg(tint.picked))
        .when(enabled, |el| {
            el.cursor_pointer().hover(move |s| match picked {
                true => s.bg(tint.picked_hover),
                false => s.bg(tint.hover),
            })
        })
        .when(!enabled, |el| el.opacity(0.45))
}

/// 选中那一行行尾的勾（主色）。
pub fn check(cx: &App) -> Icon {
    Icon::new(IconName::Check)
        .size(px(14.))
        .ml_auto()
        .flex_none()
        .text_color(ui::pick_tint(cx).mark)
}

/// 行里名字后面的小字（第六版 `.sub`）。
pub fn sub(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(fonts::chat_px(12.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
}

/// 空着的一栏写一句（无模型可选、无思考深度）。
pub fn empty(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(10.))
        .py(px(7.))
        .text_size(fonts::chat_px(13.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
}

/// 思考深度写成字（空的是默认）。
pub fn effort_label(level: &str) -> String {
    match level {
        "" | "auto" | "default" => trc("思考深度", "默认").to_string(),
        "none" => tr("不思考").to_string(),
        "minimal" => tr("最低").to_string(),
        "ultra" => trc("思考深度", "极致").to_string(),
        other => fr_core::task_text::effort(other),
    }
}

/// 一种权限模式：图标、名字、说明。
pub(crate) struct ModeInfo {
    pub(crate) id: &'static str,
    pub(crate) icon: IconName,
    pub(crate) name: &'static str,
    pub(crate) about: &'static str,
}

/// 认得的权限模式（[`fr_core::agent::Mode`] 的编号），按这个先后排。
pub(crate) const MODES: [ModeInfo; 5] = [
    ModeInfo {
        id: "supervised",
        icon: IconName::Lock,
        name: tr_key("每次询问"),
        about: tr_key("运行命令、修改文件前先询问。"),
    },
    ModeInfo {
        id: "edits",
        icon: IconName::Pen,
        name: tr_key("自动接受修改"),
        about: tr_key("修改文件时不询问，其他操作先询问。"),
    },
    ModeInfo {
        id: "plan",
        icon: IconName::List,
        name: tr_key("规划"),
        about: tr_key("只读取代码并给出方案，不修改文件。"),
    },
    ModeInfo {
        id: "auto",
        icon: IconName::Shield,
        name: tr_key("自动"),
        about: tr_key("常规操作自行放行，其余先询问。"),
    },
    ModeInfo {
        id: "full",
        icon: IconName::ShieldAlert,
        name: tr_key("完全访问"),
        about: tr_key("不再询问，命令和修改直接执行。"),
    },
];

pub(crate) fn mode_info(id: &str) -> Option<&'static ModeInfo> {
    MODES.iter().find(|mode| mode.id == id)
}

/// 模式的说明，照各家自己的客户端：Claude、Codex 照各自桌面版的模式菜单，OpenCode 照它两个主代理
/// （build、plan）的说明，Codex 的「每次询问」（`untrusted`）照它命令行的帮助，Antigravity 照它 ACP
/// 报的模式说明。其余用 [`MODES`] 里的。
pub(crate) fn mode_about(agent: Agent, id: &str) -> &'static str {
    match (agent, id) {
        (Agent::Claude, "supervised") => tr_key("使用新工具、打开新网站前先询问。"),
        (Agent::Claude, "edits") => tr_key("自动接受所有文件修改。"),
        (Agent::Claude, "plan") => tr_key("先制定计划，再动手修改。"),
        (Agent::Claude, "auto") => tr_key("自行运行，遇到看似不安全的操作时停下询问。"),
        (Agent::Claude, "full") => tr_key("从不停下询问，即使操作不安全。"),
        (Agent::Codex, "supervised") => {
            tr_key("只有可信的命令（如 ls、cat）直接运行，其余先询问。")
        }
        (Agent::Codex, "edits") => tr_key("编辑工作区外的文件、联网前总是先询问。"),
        (Agent::Codex, "auto") => tr_key("只在操作被判定为可能不安全时询问。"),
        (Agent::Codex, "full") => tr_key("不受限制地联网、访问电脑上的任何文件。"),
        (Agent::OpenCode, "edits") => tr_key("默认代理，按配置的权限执行工具。"),
        (Agent::OpenCode, "plan") => tr_key("只读代理，先探索代码、规划工作，不动手实现。"),
        (Agent::Agy, "supervised") => tr_key("按权限设置，编辑文件和运行命令前先询问。"),
        (Agent::Agy, "edits") => tr_key("工作区内的文件修改直接接受。"),
        (Agent::Agy, "auto") => tr_key("修改和安全的命令直接执行，不可撤销的操作前先询问。"),
        (Agent::Agy, "plan") => tr_key("先仔细规划，再动手执行。"),
        _ => mode_info(id).map_or("", |mode| mode.about),
    }
}

/// 各家的图标（和预设里的一样）。
pub fn agent_icon(agent: Agent, size: f32, cx: &App) -> Icon {
    let name = match agent {
        Agent::Claude => "claude-code",
        Agent::Codex => "openai",
        Agent::OpenCode => "opencode",
        Agent::Agy => "antigravity",
    };
    presets::icon(name)
        .size(px(size))
        .text_color(presets::color(name, None, cx))
}

/// 对话会话交给 kuaid 的命令：整条预设命令。kuaid 只用其中的程序、前面设的环境变量
/// （`CLAUDE_CONFIG_DIR=… claude`）和 Claude 的 `--settings` 里的 `env`，终端界面的参数
/// （`codex --no-alt-screen`）不带。
pub fn chat_command(command: &str) -> String {
    command.trim().to_string()
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{
        mode_about, mode_info, model_hit, tier_choices, tier_detail, tier_in, tier_label, tier_rows,
    };
    use fr_core::agent::{Model, TIER_STANDARD, Tier};

    fn model(tiers: &[&str]) -> Model {
        Model {
            id: "gpt-6.2-sol".into(),
            tiers: tiers
                .iter()
                .map(|id| Tier {
                    id: id.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn 模型搜索每个词都要对上() {
        let hit = |query| model_hit(query, "claude-opus-5-5", "Opus 5.5", "Most capable");
        assert!(hit(""));
        assert!(hit("OPUS"));
        assert!(hit("opus 5"));
        assert!(hit("capable 5-5"));
        assert!(!hit("opus haiku"));
    }

    #[test]
    fn 速度档() {
        assert!(tier_choices(&model(&[])).is_empty());
        let ids: Vec<_> = tier_choices(&model(&["priority", "ultrafast"]))
            .into_iter()
            .map(|tier| tier.id)
            .collect();
        assert_eq!(ids, [TIER_STANDARD, "priority", "ultrafast"]);

        let sol = model(&["priority", "ultrafast"]);
        let astra = model(&["priority"]);
        assert_eq!(tier_in(&sol, "ultrafast", "priority"), "ultrafast");
        // 选过的这个模型没有，用程序配置的；都没有是标准
        assert_eq!(tier_in(&astra, "ultrafast", "priority"), "priority");
        assert_eq!(tier_in(&astra, "", "priority"), "priority");
        assert_eq!(tier_in(&astra, "ultrafast", ""), TIER_STANDARD);
        assert_eq!(tier_in(&model(&[]), "priority", "priority"), TIER_STANDARD);
        assert_eq!(tier_in(&sol, TIER_STANDARD, "priority"), TIER_STANDARD);

        assert_eq!(tier_label(TIER_STANDARD, ""), "标准");
        assert_eq!(tier_label("priority", "Fast"), "快速");
        assert_eq!(tier_label("fast", "Fast"), "快速");
        assert_eq!(tier_label("ultrafast", "Ultrafast"), "极速");
        assert_eq!(tier_label("flex", "Flex"), "Flex");

        // 程序给了说明就用程序的，Claude 的快速模式没给，用我们写的
        let tier = |id: &str, detail: &str| Tier {
            id: id.into(),
            detail: detail.into(),
            ..Default::default()
        };
        assert_eq!(tier_detail(&tier("priority", "Fastest")), "Fastest");
        assert!(!tier_detail(&tier("fast", "")).is_empty());
        assert!(tier_detail(&tier("flex", "")).is_empty());
    }

    /// 速度一节列这个程序所有模型的档（换模型时弹层不跳），这个模型没有的灰着。
    #[test]
    fn 速度一节的行() {
        let models = [
            model(&["priority", "ultrafast"]),
            model(&["priority"]),
            model(&[]),
        ];
        let rows = |model: Option<&Model>| -> Vec<(String, bool)> {
            tier_rows(&models, model)
                .into_iter()
                .map(|(tier, usable)| (tier.id, usable))
                .collect()
        };
        let all = |a: bool, b: bool| {
            vec![
                (TIER_STANDARD.to_string(), true),
                ("priority".to_string(), a),
                ("ultrafast".to_string(), b),
            ]
        };
        assert_eq!(rows(Some(&models[0])), all(true, true));
        assert_eq!(rows(Some(&models[1])), all(true, false));
        assert_eq!(rows(Some(&models[2])), all(false, false));
        assert_eq!(rows(None), all(false, false));
        // 程序的模型都没有速度档：没有这一节
        assert!(tier_rows(&[model(&[])], None).is_empty());
    }

    /// 模式说明照各家自己的客户端，不认得的用通用的。
    #[test]
    fn 模式说明按程序() {
        use fr_core::agent::Agent;
        assert_eq!(
            mode_about(Agent::Codex, "auto"),
            "只在操作被判定为可能不安全时询问。"
        );
        assert_eq!(
            mode_about(Agent::Claude, "auto"),
            "自行运行，遇到看似不安全的操作时停下询问。"
        );
        assert_ne!(
            mode_about(Agent::OpenCode, "plan"),
            mode_about(Agent::Claude, "plan")
        );
        // OpenCode 没有「自动」，用通用的
        assert_eq!(
            mode_about(Agent::OpenCode, "auto"),
            mode_info("auto").unwrap().about
        );
        assert_eq!(mode_about(Agent::Claude, "nope"), "");
    }
}
