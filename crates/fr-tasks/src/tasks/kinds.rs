//! 步骤、任务种类在编辑框、详情、一次运行里共用的两样：图标，插件不在时写什么、能怎么办。

use fr_core::tf;
use fr_front::remote::{RemoteLack, lacking};
use fr_front::task_edit::KindMark;
use fr_ui::app_state::AppState;
use fr_ui::plugin_host::HostPlugins;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// [`KindMark`] 画成图标。
pub(super) fn mark(mark: &KindMark, size: f32, color: Hsla) -> AnyElement {
    let icon = match mark.name.as_str() {
        "" => return ui::plugin_mark(&mark.svg, size, color),
        "bolt" => IconName::Zap,
        "prompt" => IconName::Terminal,
        "gitBranch" => IconName::GitBranch,
        "circleCheck" => IconName::CircleCheck,
        _ => IconName::Unplug,
    };
    (Icon::new(icon).size(px(size)).flex_none())
        .text_color(color)
        .into_any_element()
}

/// 一台主机上装着的插件：用着的那一样不在了，才去读。
pub(super) struct Lacks {
    app: Entity<AppState>,
    list: Option<(String, Entity<HostPlugins>, Subscription)>,
}

impl Lacks {
    pub(super) fn new(app: Entity<AppState>) -> Self {
        Self { app, list: None }
    }

    /// 主机 `host` 上缺插件 `plugin` 的那一样（`kind` 是 `step`、`job`，`id` 是「插件/编号」）写什么、能怎么办。
    /// 列表还没读到时不给按钮：没装还是停用了还不知道。
    pub(super) fn look(
        &mut self,
        host: &str,
        kind: &str,
        plugin: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> RemoteLack {
        let list = match &self.list {
            Some((of, list, _)) if of == host => list.clone(),
            _ => {
                let list = HostPlugins::of(&self.app, host, cx);
                let watch = cx.observe(&list, |_, _, cx| cx.notify());
                // 别处早就读过的那一份可能旧了
                let load = list.clone();
                cx.defer(move |cx| load.update(cx, |list, cx| list.load(cx)));
                self.list = Some((host.to_string(), list.clone(), watch));
                list
            }
        };
        let known = (list.read(cx).plugins()).map(|plugins| lacking(plugins, kind, plugin, id));
        known
            .filter(|lack| !lack.text.is_empty())
            .unwrap_or_else(|| RemoteLack {
                text: tf!("需要插件「{name}」", name = plugin),
                ..RemoteLack::default()
            })
    }

    /// 「启用插件」。
    pub(super) fn enable(&self, plugin: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, list, _)) = &self.list {
            (list.clone()).update(cx, |list, cx| list.enable_dialog(plugin, window, cx));
        }
    }
}
