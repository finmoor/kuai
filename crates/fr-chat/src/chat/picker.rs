//! 对话页、新建会话页共用的弹层零件：输入框底下点开弹层的按钮（第六版 `.ctlb`）、模式。选模型的弹层是
//! [`fr_ui::ai_pick`]，分栏的标题和行在 [`fr_ui::pick`]。

use std::rc::Rc;

use fr_core::agent::TIER_STANDARD;
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub use fr_ui::pick::{check, empty, mark, row};

/// 这个模型实际用的速度档（和手机版共用）。
pub use fr_core::agent_view::tier_in;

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

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{mode_about, tier_in};
    use fr_core::agent::{Model, TIER_STANDARD, Tier};
    use fr_core::agent_view::{tier_choices, tier_detail, tier_label};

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
        assert_eq!(tier_detail(&tier("priority", "Fastest"), false), "Fastest");
        assert!(tier_detail(&tier("priority", "Fastest"), true).starts_with("Fastest\n"));
        assert!(!tier_detail(&tier("fast", ""), false).is_empty());
        assert!(tier_detail(&tier("flex", ""), false).is_empty());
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
