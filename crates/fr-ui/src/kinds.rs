//! 插件带来的步骤、任务种类、运行环境在各处共用的两样：图标，插件不在时写什么、能怎么办。

use std::collections::HashMap;
use std::rc::Rc;

use fr_core::{offers, tf};
use fr_front::remote::{RemoteLack, lacking};
use fr_front::task_edit::KindMark;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::plugin_host::HostPlugins;
use crate::ui;

/// [`KindMark`] 画成图标。
pub fn mark(mark: &KindMark, size: f32, color: Hsla) -> AnyElement {
    let icon = match mark.name.as_str() {
        "" => return ui::plugin_mark(&mark.svg, size, color),
        "bolt" => IconName::Zap,
        "prompt" => IconName::Terminal,
        "gitBranch" => IconName::GitBranch,
        "circleCheck" => IconName::CircleCheck,
        "monitor" => IconName::Monitor,
        "container" => IconName::Container,
        _ => IconName::Unplug,
    };
    (Icon::new(icon).size(px(size)).flex_none())
        .text_color(color)
        .into_any_element()
}

/// 一台主机上装着的插件：用着的那一样不在了，才去读。
pub struct Lacks {
    app: Entity<AppState>,
    list: Option<(String, Entity<HostPlugins>, Subscription)>,
    /// 读到的列表和主机推来的对不上（别处装了、停用了插件）、已经重读过的：哪一样，那时在不在
    stale: HashMap<String, bool>,
}

impl Lacks {
    pub fn new(app: Entity<AppState>) -> Self {
        Self {
            app,
            list: None,
            stale: HashMap::new(),
        }
    }

    /// 主机 `host` 上缺插件 `plugin` 的那一样（`kind` 是 `step`、`job`、`runner`，`id` 是「插件/编号」）写什么、
    /// 能怎么办。列表还没读到时不给按钮：没装还是停用了还不知道。
    pub fn look(
        &mut self,
        host: &str,
        kind: &str,
        plugin: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> RemoteLack {
        self.known(host, kind, plugin, id, cx)
            .unwrap_or_else(|| RemoteLack {
                text: tf!("需要插件「{name}」", name = plugin),
                ..RemoteLack::default()
            })
    }

    /// 同 [`Self::look`]，在的、列表还没读到的是 None。
    pub fn known(
        &mut self,
        host: &str,
        kind: &str,
        plugin: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<RemoteLack> {
        let list = self.list(host, cx);
        let lack = lacking(list.read(cx).plugins()?, kind, plugin, id);
        // 在不在照主机推来的，列表只说为什么不在
        let machine = self.app.read(cx).ssh_machine(host).unwrap_or_default();
        let has = (offers::anywhere(&machine, kind).iter()).any(|offer| offer.key() == id);
        if has == lack.text.is_empty() {
            self.stale.remove(id);
        } else if self.stale.insert(id.to_string(), has) != Some(has) {
            cx.defer(move |cx| list.update(cx, |list, cx| list.load(cx)));
        }
        (!has).then_some(lack).filter(|lack| !lack.text.is_empty())
    }

    /// 主机 `host` 上插件 `plugin` 的版本；没装、列表还没读到的是空的。
    pub fn version(&mut self, host: &str, plugin: &str, cx: &mut Context<Self>) -> String {
        let list = self.list(host, cx);
        (list.read(cx).row(plugin)).map_or_else(String::new, |row| row.version.clone())
    }

    fn list(&mut self, host: &str, cx: &mut Context<Self>) -> Entity<HostPlugins> {
        if let Some((of, list, _)) = &self.list
            && of == host
        {
            return list.clone();
        }
        let list = HostPlugins::of(&self.app, host, cx);
        let watch = cx.observe(&list, |_, _, cx| cx.notify());
        // 别处早就读过的那一份可能旧了
        let load = list.clone();
        cx.defer(move |cx| load.update(cx, |list, cx| list.load(cx)));
        self.list = Some((host.to_string(), list.clone(), watch));
        list
    }

    /// 「启用插件」。
    pub fn enable(&self, plugin: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, list, _)) = &self.list {
            (list.clone()).update(cx, |list, cx| list.enable_dialog(plugin, window, cx));
        }
    }
}

/// 点了「安装插件…」：去插件库里它那一页。
pub type OnInstall = Rc<dyn Fn(&mut Window, &mut App)>;

/// 插件不在了的那一样：缺什么，和去处理的按钮。`kind`、`plugin`、`id` 同 [`Lacks::look`]；`size` 是字号。
#[allow(clippy::too_many_arguments)]
pub fn lack_row(
    lacks: &Entity<Lacks>,
    host: &str,
    kind: &str,
    plugin: &str,
    id: &str,
    size: f32,
    install: OnInstall,
    cx: &mut App,
) -> Vec<AnyElement> {
    let lack = lacks.update(cx, |lacks, cx| lacks.look(host, kind, plugin, id, cx));
    let name = format!("{kind} {id}");
    let mend = mend_button(lacks, &lack, &name, plugin, install);
    let text = ui::clipped(
        SharedString::from(format!("lack {name}")),
        lack.text.clone(),
    )
    .test_support()
    .aria_label(lack.text)
    .flex_1()
    .text_size(ui::text_px(size))
    .text_color(cx.theme().warning);
    std::iter::once(text.into_any_element())
        .chain(mend.map(|button| button.into_any_element()))
        .collect()
}

/// 「启用插件」「安装插件…」；不能办的、列表还没读到的没有。`name` 是「种类 插件/编号」。
pub fn mend_button(
    lacks: &Entity<Lacks>,
    lack: &RemoteLack,
    name: &str,
    plugin: &str,
    install: OnInstall,
) -> Option<Button> {
    let (lacks, plugin) = (lacks.clone(), plugin.to_string());
    let enable = match lack.action.as_str() {
        "" => return None,
        action => action != "install",
    };
    Some(
        Button::new(SharedString::from(format!("mend {name}")))
            .small()
            .secondary()
            .flex_none()
            .label(lack.button.clone())
            .on_click(move |_, window, cx| match enable {
                true => lacks.update(cx, |lacks, cx| lacks.enable(&plugin, window, cx)),
                false => install(window, cx),
            }),
    )
}
