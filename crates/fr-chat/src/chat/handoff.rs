//! 转交（kuaid 的 `agent::handoff`）的菜单：选一个能开成对话的预设，在同一个目录开新的对话会话，带上
//! 这个会话的对话，原会话的程序结束。会话页顶栏的「转交」、额度用完时输入框上方的「转交」都弹它。

use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::preset::Preset;
use fr_core::tf;
use fr_ui::presets;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 能接手的一个预设。
#[derive(Clone)]
pub struct Choice {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) icon: String,
    pub(crate) hue: Option<usize>,
    /// 订阅本周已用多少（「本周额度已用 34%」）；还没问到是 None
    pub(crate) used: Option<String>,
}

/// 主机 `machine` 上能接手的预设：能开成对话的、没隐藏的，按排的先后。
pub fn takers(machine: &str, cx: &App) -> Vec<Preset> {
    let host = presets::machine_id(machine, cx);
    (presets::all(machine, cx).into_iter())
        .filter(|preset| preset.shown)
        .filter(|preset| preset.chat_program(&host).is_some())
        .collect()
}

pub fn choices(machine: &str, cx: &App) -> Vec<Choice> {
    (takers(machine, cx).into_iter())
        .map(|preset| Choice {
            used: fr_ui::quota_state::weekly_used(machine, &preset.name, cx)
                .map(|used| tf!("{window}额度已用 {n}%", window = tr("本周"), n = used)),
            name: fr_ui::presets::program_name(&preset, true),
            id: preset.id,
            icon: preset.icon,
            hue: preset.hue,
        })
        .collect()
}

/// 点了一个预设：它的编号。
pub type Pick = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// 菜单：标题、各预设、最下面一行说带上什么。
pub fn menu(menu: PopupMenu, choices: &[Choice], pick: Pick, cx: &App) -> PopupMenu {
    let muted = cx.theme().muted_foreground;
    let mut menu = menu.min_w(px(280.)).label(tr("在新会话中继续"));
    for choice in choices {
        let logo = fr_ui::logo::logo(choice.icon.clone(), choice.hue, 14.);
        let (name, used) = (choice.name.clone(), choice.used.clone());
        let (pick, id) = (pick.clone(), choice.id.clone());
        menu = menu.item(
            PopupMenuItem::element(move |_, _| {
                h_flex()
                    .gap(px(8.))
                    .child(logo.clone())
                    .child(div().flex_1().child(name.clone()))
                    .children(
                        used.clone()
                            .map(|used| div().text_xs().text_color(muted).child(used)),
                    )
            })
            .on_click(move |_, window, cx| pick(id.clone(), window, cx)),
        );
    }
    menu.separator().item(
        PopupMenuItem::element(move |_, _| {
            div()
                .max_w(px(300.))
                .text_xs()
                .text_color(muted)
                .whitespace_normal()
                .child(tr("新会话读取原会话的记录后继续，原会话保留。"))
        })
        .disabled(true),
    )
}
