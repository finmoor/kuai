//! 对话页、新建会话页共用的弹层零件：输入框底下点开弹层的按钮（第六版 `.ctlb`）、模式、思考深度和速度档的
//! 说法、各家的图标。分栏的标题和行、搜索框在 [`fr_ui::pick`]。

use std::rc::Rc;

use fr_core::agent::{Model, TIER_STANDARD, Tier};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_ui::{fonts, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub use fr_ui::pick::{
    check, empty, list_high, mark, model_line, row, search_box, section_head, sub,
};
pub use fr_ui::ui::{SEARCH_FROM, model_hit};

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

/// 「速度」（行见 [`tier_rows`]）：右边一排分段，悬停看说明；这个模型没有的灰着、点不了。`current`
/// 空着（模型没有速度档）算标准。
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
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let (primary, on_primary) = (theme.primary, theme.primary_foreground);
    let segs = choices.iter().map(|(tier, usable)| {
        let (id, pick) = (tier.id.clone(), on_pick.clone());
        let detail = match usable {
            true => tier_detail(tier),
            false => tr("当前模型不支持此速度。").to_string(),
        };
        let on = tier.id == current;
        let label = tier_label(&tier.id, &tier.name);
        h_flex()
            .id(SharedString::from(format!("{prefix}-tier-{id}")))
            .test_support()
            .aria_label(label.clone())
            .h(px(24.))
            .px(px(10.))
            .rounded(px(6.))
            .text_size(fonts::chat_px(12.5))
            .text_color(if on { on_primary } else { muted })
            .when(on, |el| el.bg(primary))
            .when(!usable, |el| el.opacity(0.42))
            .child(label)
            .when(!detail.is_empty(), |el| {
                el.tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
            })
            .when(*usable && !on, |el| {
                el.cursor_pointer()
                    .hover(|s| s.text_color(fg))
                    .on_click(move |_, window, cx| pick(id.clone(), window, cx))
            })
    });
    h_flex()
        .pl(px(10.))
        .pr(px(6.))
        .py(px(6.))
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .text_size(fonts::chat_px(12.))
                .text_color(muted)
                .child(tr("速度")),
        )
        .child(
            h_flex()
                .flex_none()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(8.))
                .bg(theme.list_hover)
                .children(segs),
        )
}

/// 按钮上模型名后面的闪电：不是标准速度时有。
pub fn tier_mark(tier: &str, cx: &App) -> Option<Icon> {
    (!tier.is_empty() && tier != TIER_STANDARD).then(|| {
        Icon::new(IconName::Zap)
            .size(px(13.))
            .text_color(cx.theme().muted_foreground)
    })
}

/// 输入框底下点开弹层的按钮：字和图标由外面给，悬停有底色，点开着是主色的淡底和字。
#[derive(IntoElement)]
pub struct Trigger {
    id: ElementId,
    content: AnyElement,
    open: bool,
    /// 平时是次要文字的颜色（模式、上下文）
    muted: bool,
    /// 只写着、点了没有可选的
    off: bool,
    square: bool,
    /// 上面的字（读屏、界面测试按它找）
    name: SharedString,
}

impl Trigger {
    pub fn new(id: impl Into<ElementId>, content: AnyElement) -> Self {
        Self {
            id: id.into(),
            content,
            open: false,
            muted: false,
            off: false,
            square: false,
            name: SharedString::default(),
        }
    }

    pub fn named(mut self, name: SharedString) -> Self {
        self.name = name;
        self
    }

    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    pub fn off(mut self) -> Self {
        self.off = true;
        self
    }

    /// 里面只有一个图标、圆环：方的
    pub fn square(mut self) -> Self {
        self.square = true;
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
        let (active, act) = (theme.list_active, theme.link);
        h_flex()
            .id(self.id)
            .test_support()
            .when(!self.name.is_empty(), |el| {
                let name = self.name.clone();
                el.aria_label(self.name).when(self.square, |el| {
                    el.tooltip(move |window, cx| ui::tip(name.clone(), window, cx))
                })
            })
            .min_w_0()
            .h(px(26.))
            .map(|el| match self.square {
                true => el.w(px(26.)).justify_center(),
                false => el.px(px(9.)),
            })
            .gap(px(6.))
            .rounded(px(13.))
            .whitespace_nowrap()
            .text_size(fonts::chat_px(12.5))
            .text_color(if self.muted { muted } else { fg })
            .when(!self.off, |el| el.cursor_pointer())
            .map(|el| match (self.open, self.off) {
                (true, _) => el.bg(active).text_color(act),
                (false, true) => el,
                (false, false) => el.hover(|s| s.bg(hover).text_color(fg)),
            })
            .child(self.content)
    }
}

/// 思考深度写成字（空的是默认）：和手机版共用。
pub use fr_core::task_text::effort_label;

/// 一种权限模式：图标、名字。
pub struct ModeInfo {
    pub id: &'static str,
    pub icon: IconName,
    pub name: &'static str,
    /// 说明和 [`mode_about`] 的不一样的
    pub about: Option<&'static str>,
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
        about: None,
    }
}

/// 「规划」拦不住的会话里的它（[`fr_core::agent::Caps::loose`]）。
static LOOSE_PLAN: ModeInfo = ModeInfo {
    about: Some(fr_core::agent_view::LOOSE_PLAN),
    ..MODES[2]
};

pub fn mode_info(id: &str) -> Option<&'static ModeInfo> {
    MODES.iter().find(|mode| mode.id == id)
}

/// 程序能切的模式（认得的那几种，按固定的先后）：`have` 是程序报的。
pub fn modes_of(have: &[fr_core::agent::Mode]) -> Vec<&'static ModeInfo> {
    (MODES.iter())
        .filter(|mode| have.iter().any(|m| m.id == mode.id))
        .collect()
}

/// 会话里能切的模式。
pub fn modes_in(caps: &fr_core::agent::Caps) -> Vec<&'static ModeInfo> {
    (modes_of(&caps.modes).into_iter())
        .map(|mode| match caps.loose && mode.id == LOOSE_PLAN.id {
            true => &LOOSE_PLAN,
            false => mode,
        })
        .collect()
}

/// 模式的说明（和手机版共用）。
pub use fr_core::agent_view::mode_about;

/// 模式按钮（对话输入框旁、新建会话页）：图标、名字。`unset`：不知道是哪种时写的。
pub fn mode_trigger(id: impl Into<ElementId>, mode: &str, unset: &'static str) -> Trigger {
    let info = mode_info(mode);
    let name: SharedString = match (info, mode.is_empty()) {
        (Some(info), _) => tr(info.name).into(),
        (None, true) => unset.into(),
        (None, false) => mode.to_string().into(),
    };
    let content = h_flex()
        .gap(px(6.))
        .child(Icon::new(info.map_or(IconName::Shield, |info| info.icon)).size(px(14.)))
        .child(name.clone());
    Trigger::new(id, content.into_any_element())
        .muted()
        .named(name)
}

/// 点了一种模式（编号）。
pub type OnMode = Rc<dyn Fn(&'static str, &mut App)>;

/// 几种模式各占一行：名字，下面是说明，现在的那种带勾。点了一种交给 `on_pick`。`key` 让各处的元素
/// 编号不重。
pub fn modes_section(
    key: &str,
    agent: Program,
    current: &str,
    modes: &[&'static ModeInfo],
    on_pick: OnMode,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex().w_full().children(modes.iter().map(|info| {
        let picked = info.id == current;
        let (on_pick, id) = (on_pick.clone(), info.id);
        let about = tr(info.about.unwrap_or_else(|| mode_about(agent, info.id)));
        row(
            SharedString::from(format!("{key}-mode-{id}")),
            true,
            picked,
            cx,
        )
        .test_support()
        .aria_label(tr(info.name))
        .child(
            v_flex().flex_1().min_w_0().child(tr(info.name)).child(
                div()
                    .text_size(fonts::chat_px(12.))
                    .line_height(relative(1.42))
                    .whitespace_normal()
                    .text_color(muted)
                    .child(about),
            ),
        )
        .when(picked, |el| el.child(check(cx)))
        .when(!picked, |el| el.on_click(move |_, _, cx| on_pick(id, cx)))
    }))
}

/// 选了一档思考深度（给的是编号）。
pub type PickEffort = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// 思考深度：标题右边写现在的一档，下面一条能点的刻度，左边快、右边深。按程序设置的（`levels` 里空的那
/// 档）写「默认」，刻度上没有圆点；选过别的时右边能点回「默认」。`key` 让各处的元素编号不重。
pub fn effort_section(
    key: &str,
    levels: &[String],
    current: &str,
    on_pick: PickEffort,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
    let track = fg.opacity(0.14);
    let back = levels.iter().any(String::is_empty) && !current.is_empty();
    let levels: Vec<&String> = levels.iter().filter(|level| !level.is_empty()).collect();
    let at = levels.iter().position(|level| *level == current);
    let last = levels.len().saturating_sub(1);
    let stops = levels.iter().enumerate().map(|(n, level)| {
        let half = |shown: bool, used: bool| {
            div()
                .flex_1()
                .h(px(4.))
                .when(shown, |el| el.bg(if used { primary } else { track }))
        };
        let (id, pick) = (level.to_string(), on_pick.clone());
        let name = effort_label(level);
        let tip = SharedString::from(name.clone());
        div()
            .id(SharedString::from(format!("{key}-effort-{level}")))
            .test_support()
            .aria_label(name)
            .relative()
            .flex_1()
            .h(px(26.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(half(n > 0, at.is_some_and(|at| n <= at)))
            .child(half(n < last, at.is_some_and(|at| n < at)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match at == Some(n) {
                        true => div().size(px(16.)).rounded_full().bg(primary),
                        false => div().size(px(7.)).rounded_full().bg(match at {
                            Some(at) if n < at => primary,
                            _ => theme.muted_foreground.opacity(0.55),
                        }),
                    }),
            )
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(move |_, window, cx| pick(id.clone(), window, cx))
    });
    let small = |text: &'static str| {
        div()
            .text_size(fonts::chat_px(12.))
            .text_color(muted)
            .child(text)
    };
    v_flex()
        .child(
            section_head(tr("思考深度"), cx)
                .when(back, |head| {
                    let pick = on_pick.clone();
                    head.child(
                        ui::link_text(
                            SharedString::from(format!("{key}-effort-")),
                            effort_label(""),
                            cx,
                        )
                        .test_support()
                        .on_click(move |_, window, cx| pick(String::new(), window, cx)),
                    )
                })
                .child(div().text_color(fg).child(effort_label(current))),
        )
        .child(h_flex().px(px(4.)).children(stops))
        .child(
            h_flex()
                .justify_between()
                .px(px(10.))
                .pb(px(6.))
                .child(small(tr("更快")))
                .child(small(tr("更聪明"))),
        )
}

/// 各家的图标（程序表的 `logo`，和预设里的一样）；没有的画机器人。
pub fn agent_icon(agent: Program, size: f32, cx: &App) -> Icon {
    let name = agent.spec().logo.unwrap_or("bot");
    presets::icon(name)
        .size(px(size))
        .text_color(presets::color(name, None, cx))
}

/// 开对话会话时程序的图标：程序表里没有图标的（通用的 ACP 程序），画开它的预设的图标（`icon`、`hue`，
/// 空的画 [`agent_icon`] 的）。
pub fn chat_icon(agent: Program, icon: &str, hue: Option<usize>, size: f32, cx: &App) -> Icon {
    match (agent.logo, icon.is_empty()) {
        (None, false) => presets::icon(icon)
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
        use fr_core::program::Program;
        assert_eq!(
            mode_about(Program::CODEX, "auto"),
            "仅在操作可能不安全时询问。"
        );
        assert_eq!(
            mode_about(Program::CLAUDE, "auto"),
            "仅在操作可能不安全时询问。"
        );
        assert_ne!(
            mode_about(Program::OPENCODE, "plan"),
            mode_about(Program::CLAUDE, "plan")
        );
        // OpenCode 没有「自动」，用通用的
        assert_eq!(
            mode_about(Program::OPENCODE, "auto"),
            fr_core::agent_view::mode_text("auto").unwrap().about
        );
        assert_eq!(mode_about(Program::CLAUDE, "nope"), "");
    }

    #[test]
    fn 规划拦不住的会话_说明写明() {
        let mut caps = fr_core::agent::Caps {
            modes: ["plan", "auto"]
                .map(|id| fr_core::agent::Mode {
                    id: id.into(),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let abouts = |caps: &_| super::modes_in(caps).iter().map(|one| one.about).collect();
        let usual: Vec<_> = abouts(&caps);
        assert_eq!(usual, [None, None]);
        caps.loose = true;
        let loose: Vec<_> = abouts(&caps);
        assert_eq!(loose, [Some(fr_core::agent_view::LOOSE_PLAN), None]);
    }
}
