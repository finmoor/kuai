//! 插件带来的命令（[`fr_core::offers`] 的 `command`）：会话、文件、仓库的右键菜单最下面一组，右边小字写是
//! 哪个插件的。点了交给主机上的插件做：回一句话就提示一次，要打开网址、复制的在这台电脑上做。

use fr_core::offers::Offer;
use fr_core::plugins::{Outcome, RunAsk, Target};
use fr_core::tf;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;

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
        let (name, plugin) = (command.shown().to_string(), command.plugin.clone());
        let item = PopupMenuItem::element(move |_, cx| {
            let muted = cx.theme().muted_foreground;
            h_flex()
                .id(id.clone())
                .test_support()
                .w_full()
                .gap(px(16.))
                .child(div().flex_1().min_w_0().child(name.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::ui::text_px(12.))
                        .text_color(muted)
                        .child(plugin.clone()),
                )
        });
        menu = menu.item(item.on_click(move |_, window, cx| {
            run(&app, &machine, command.clone(), target.clone(), window, cx)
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

fn run(
    app: &Entity<AppState>,
    machine: &str,
    command: Offer,
    target: Target,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(conn) = app.read(cx).live_conn(machine) else {
        return;
    };
    let name = command.shown().to_string();
    let done = conn.plugin_run(&RunAsk {
        plugin: command.plugin,
        command: command.id,
        target,
    });
    window
        .spawn(cx, async move |cx| {
            let done = done.await;
            cx.update(|window, cx| match done {
                Ok(done) => apply(&name, &done, window, cx),
                Err(err) => {
                    let title = tf!("「{name}」失败", name = name);
                    let note = crate::failure::failed(title, &format!("{err:#}"));
                    window.push_notification(note, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// 照插件回的做：复制、打开网址、提示一句。
fn apply(name: &str, done: &Outcome, window: &mut Window, cx: &mut App) {
    if !done.copy.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(done.copy.clone()));
    }
    if !done.url.is_empty() {
        crate::shell::report(crate::shell::open_link(&done.url), window, cx);
    }
    let text = done.note();
    if !text.is_empty() {
        let note = Notification::info(text).title(name.to_string());
        window.push_notification(note, cx);
    }
}
