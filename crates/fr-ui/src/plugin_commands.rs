//! 插件带来的命令（[`fr_core::offers`] 的 `command`）：各处右键菜单最下面一组，右边小字写是哪个插件的；对话
//! 输入框里打 `/`、快速打开里也有。点了交给主机上的插件做，做完照它回的办（[`plugin_work`]）。

use fr_core::offers::Offer;
use fr_core::plugins::{Outcome, RunAsk, Target, method};
use fr_core::tf;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::app_state::AppState;
use crate::plugin_work::{self, Job};

/// 菜单最下面加上主机 `machine` 的插件对 `target` 这种对象的命令；没有的、主机没连着的不加。
pub fn items(
    menu: PopupMenu,
    app: &Entity<AppState>,
    machine: &str,
    target: Target,
    cx: &App,
) -> PopupMenu {
    let Some(conn) = app.read(cx).live_conn(machine) else {
        return menu;
    };
    let commands = fr_core::offers::commands(&conn.hello.machine, &target.kind);
    if commands.is_empty() {
        return menu;
    }
    let mut menu = menu.separator();
    for command in commands {
        let (app, machine, target) = (app.clone(), machine.to_string(), target.clone());
        let id = SharedString::from(format!("plugin-command-{}-{}", command.plugin, command.id));
        let (name, by) = (command.shown().to_string(), command.by().to_string());
        let icon = command.icon.clone();
        let item = PopupMenuItem::element(move |_, cx| {
            let muted = cx.theme().muted_foreground;
            h_flex()
                .id(id.clone())
                .test_support()
                .w_full()
                .gap(px(8.))
                .when(!icon.is_empty(), |row| {
                    row.child(crate::ui::plugin_mark(&icon, 14., muted))
                })
                .child(div().flex_1().min_w_0().child(name.clone()))
                .when(!by.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .pl(px(8.))
                            .text_size(crate::ui::text_px(12.))
                            .text_color(muted)
                            .child(by.clone()),
                    )
                })
        });
        menu = menu.item(item.on_click(move |_, window, cx| {
            let (command, target) = (command.clone(), target.clone());
            run(&app, &machine, command, target, window, cx, |_, _, _| {})
        }));
    }
    menu
}

/// 仓库 `entry` 的（标签、会话页里仓库那一行的右键菜单）。
pub fn repo_items(
    menu: PopupMenu,
    app: &Entity<AppState>,
    entry: &crate::settings::RepoEntry,
    cx: &App,
) -> PopupMenu {
    let target = Target {
        kind: "repo".to_string(),
        path: entry.path.clone(),
        ..Target::default()
    };
    items(menu, app, crate::machines::machine_of(entry), target, cx)
}

/// 叫主机 `machine` 上的插件运行一条。`then` 收做成了没有（取消了的算没做成），在照插件回的办之前叫：输入框里打的
/// 那条先清掉，插件回的字才接得上。
pub fn run(
    app: &Entity<AppState>,
    machine: &str,
    command: Offer,
    target: Target,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) {
    let name = command.shown().to_string();
    let job = Job {
        name: name.clone(),
        by: command.by().to_string(),
    };
    let ask = json!(RunAsk {
        plugin: command.plugin,
        command: command.id,
        target,
    });
    let (at, key) = (app.clone(), machine.to_string());
    let done = move |done: Result<Option<Outcome>, String>, window: &mut Window, cx: &mut App| {
        then(matches!(done, Ok(Some(_))), window, cx);
        finish(&at, &key, &name, done, window, cx)
    };
    plugin_work::run(app, machine, job, (method::RUN, ask), window, cx, done);
}

/// 做完了：照插件回的做；没做成的说原因，取消了的不说。
pub fn finish(
    app: &Entity<AppState>,
    key: &str,
    name: &str,
    done: Result<Option<Outcome>, String>,
    window: &mut Window,
    cx: &mut App,
) {
    match done {
        Ok(None) => {}
        Ok(Some(done)) => plugin_work::settle(app, key, name, &done, window, cx),
        Err(err) => {
            let title = tf!("「{name}」失败", name = plugin_work::titled(name));
            window.push_notification(crate::failure::failed(title, &err), cx);
        }
    }
}
