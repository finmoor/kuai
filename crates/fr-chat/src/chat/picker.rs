//! 对话页、新建会话页共用的弹层零件：输入框底下点开弹层的按钮（第六版 `.ctlb`）、分栏的标题和行、
//! 模型的搜索框、模式、思考深度和速度档的说法、各家的图标。

use std::rc::Rc;

use fr_core::agent::{Agent, Model, TIER_STANDARD, Tier};
use fr_core::i18n::tr;
use fr_ui::{fonts, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub use fr_ui::ui::{SEARCH_FROM, model_hit};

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

/// 速度档写成字（和手机版共用）。
pub(crate) use fr_core::agent_view::tier_label;

/// 悬停时的说明：程序给了就用程序的（Codex 的是英文），Claude 的快速模式没给，照它的说法写。
pub(crate) fn tier_detail(tier: &Tier) -> String {
    match (tier.detail.is_empty(), tier.id.as_str()) {
        (false, _) => tier.detail.clone(),
        (true, "fast") => tr("输出更快，按额外用量计费。").to_string(),
        _ => String::new(),
    }
}

/// 模型能选的速度档（和手机版共用）。
pub use fr_core::agent_view::tier_choices;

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

/// 这个模型实际用的速度档（和手机版共用）。
pub use fr_core::agent_view::tier_in;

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

    pub fn muted(mut self) -> Self {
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

/// 思考深度写成字（空的是默认）：和手机版共用。
pub use fr_core::task_text::effort_label;

/// 一种权限模式：图标、名字。
pub struct ModeInfo {
    pub id: &'static str,
    pub icon: IconName,
    pub name: &'static str,
}

/// 认得的权限模式（[`fr_core::agent::Mode`] 的编号），按这个先后排；名字、说明和手机版共用
/// （[`fr_core::agent_view::MODES`]），这里配图标。
pub const MODES: [ModeInfo; 5] = [
    mode(0, IconName::Lock),
    mode(1, IconName::Pen),
    mode(2, IconName::List),
    mode(3, IconName::Shield),
    mode(4, IconName::ShieldAlert),
];

const fn mode(at: usize, icon: IconName) -> ModeInfo {
    let text = &fr_core::agent_view::MODES[at];
    ModeInfo {
        id: text.id,
        icon,
        name: text.name,
    }
}

pub fn mode_info(id: &str) -> Option<&'static ModeInfo> {
    MODES.iter().find(|mode| mode.id == id)
}

/// 程序能切的模式（认得的那几种，按固定的先后）：`have` 是程序报的。
pub fn modes_of(have: &[fr_core::agent::Mode]) -> Vec<&'static ModeInfo> {
    (MODES.iter())
        .filter(|mode| have.iter().any(|m| m.id == mode.id))
        .collect()
}

/// 模式的说明（和手机版共用）。
pub use fr_core::agent_view::mode_about;

/// 模式按钮上的字：图标、名字（对话输入框旁、新建会话页）。
pub fn mode_label(info: &ModeInfo) -> Div {
    h_flex()
        .gap(px(7.))
        .text_size(fonts::chat_px(13.5))
        .child(Icon::new(info.icon).size(px(16.)))
        .child(tr(info.name))
}

/// 点了一种模式（编号）。
pub type OnMode = Rc<dyn Fn(&'static str, &mut App)>;

/// 模式那一块（第六版 `.modes`）：一排图标（悬停看名字），下面现在的模式和说明。点了一种交给
/// `on_pick`。`key` 让各处的元素编号不重。
pub fn modes_section(
    key: &str,
    agent: Agent,
    current: &str,
    modes: &[&'static ModeInfo],
    on_pick: OnMode,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    // 叠在弹层底色上的深浅：弹层和侧栏底色不一样，不用实色
    let (track, on) = (fg.opacity(0.06), fg.opacity(0.1));
    let about = tr(mode_about(agent, current)).to_string();
    let name = match mode_info(current) {
        Some(info) => tr(info.name).to_string(),
        None => current.to_string(),
    };
    let segs = h_flex()
        .p(px(2.))
        .rounded(px(9.))
        .bg(track)
        .children(modes.iter().map(|info| {
            let picked = info.id == current;
            let (on_pick, id, name) = (on_pick.clone(), info.id, tr(info.name));
            h_flex()
                .id(SharedString::from(format!("{key}-mode-{id}")))
                .flex_1()
                .h(px(28.))
                .justify_center()
                .rounded(px(7.))
                .text_color(if picked { fg } else { muted })
                .when(picked, |el| el.bg(on))
                .when(!picked, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .on_click(move |_, _, cx| on_pick(id, cx))
                })
                .child(Icon::new(info.icon).size(px(16.)))
                .tooltip(move |window, cx| ui::tip(name, window, cx))
        }));
    v_flex()
        .w_full()
        .child(
            div()
                .mb(px(7.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(tr("模式")),
        )
        .child(segs)
        .child(div().mt(px(9.)).text_size(fonts::chat_px(14.)).child(name))
        .child(
            div()
                .min_h(px(38.))
                .text_size(fonts::chat_px(12.5))
                .line_height(relative(1.5))
                .text_color(muted)
                .child(about),
        )
}

/// 各家的图标（和预设里的一样）。
pub fn agent_icon(agent: Agent, size: f32, cx: &App) -> Icon {
    let name = match agent {
        Agent::Claude => "claude-code",
        Agent::Codex => "openai",
        Agent::OpenCode => "opencode",
        Agent::Agy => "antigravity",
        Agent::Acp => "bot",
    };
    presets::icon(name)
        .size(px(size))
        .text_color(presets::color(name, None, cx))
}

/// 开对话会话时程序的图标：通用的 ACP 程序 Kuai 认不出是哪家，画开它的预设的图标（`icon`、`hue`，空的
/// 画 [`agent_icon`] 的）。
pub fn chat_icon(agent: Agent, icon: &str, hue: Option<usize>, size: f32, cx: &App) -> Icon {
    match (agent, icon.is_empty()) {
        (Agent::Acp, false) => presets::icon(icon)
            .size(px(size))
            .text_color(presets::color(icon, hue, cx)),
        _ => agent_icon(agent, size, cx),
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{mode_about, model_hit, tier_choices, tier_detail, tier_in, tier_label, tier_rows};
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
            "仅在操作可能不安全时询问。"
        );
        assert_eq!(
            mode_about(Agent::Claude, "auto"),
            "仅在操作可能不安全时询问。"
        );
        assert_ne!(
            mode_about(Agent::OpenCode, "plan"),
            mode_about(Agent::Claude, "plan")
        );
        // OpenCode 没有「自动」，用通用的
        assert_eq!(
            mode_about(Agent::OpenCode, "auto"),
            fr_core::agent_view::mode_text("auto").unwrap().about
        );
        assert_eq!(mode_about(Agent::Claude, "nope"), "");
    }
}
