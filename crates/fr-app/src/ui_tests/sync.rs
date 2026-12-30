//! 「管理此主机 › 同步」：和另一台主机（[`Ui::server`]）真的同步着，各类怎么样、开关、删除时说的话，电脑上的
//! 界面设置跟着换。

use fr_core::ledger::Class;
use fr_core::store::Store;
use fr_ui::app_state::AppState;
use fr_ui::settings::ThemeChoice;
use gpui_kit::{App, ElementId, Window};
use serde_json::{Value, json};

use super::*;
use crate::manager::Section;
use crate::testkit::{Server, until};

fn label(window: &Window, id: impl Into<ElementId>) -> String {
    let one = window.try_find(id);
    one.and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 本机存着的状态。
fn store<T>(app: &Entity<AppState>, cx: &App, read: impl FnOnce(&Store) -> T) -> Option<T> {
    (app.read(cx).machine(LOCAL)).map(|machine| read(&machine.store))
}

/// `server` 上自己加的预设叫什么。
fn presets(server: &Server) -> Vec<String> {
    let listed: Value = serde_json::from_str(&server.kuai(&["preset", "list", "--json"])).unwrap();
    let all = listed["items"].as_array().unwrap().iter();
    all.filter_map(|one| Some(one["name"].as_str()?.to_string()))
        .collect()
}

async fn open(
    section: Section,
    ws: &Entity<Workspace>,
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(section, window, cx))
    });
}

#[gpui_kit::test]
async fn 同步页_各类点开看各台_关掉一类_删预设先说别处也删_外观跟着换(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;

    // 只有本机：请加一台
    open(Section::Sync, &ws, handle, cx).await;
    until(cx, handle, "请加一台", |window, _| {
        ready(window, "sync-join")
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window, "sync-now"
    )));
    let add = ["preset", "add", "--name", "审查", "--command", "echo 1"];
    server.kuai(&add);
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);

    // 服务器上加的传来了；六类都列着，点开是两台和最近的更改
    until(cx, handle, "服务器上加的传来了", |window, _| {
        ready(window, "sync-now") && !label(window, ("sync-change", 0usize)).is_empty()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        for class in Class::ALL {
            assert!(
                shown(window, ("sync-class", class as usize)),
                "{}",
                dump(window)
            );
        }
        // 设备码写在最下面
        assert_eq!(label(window, "sync-code").len(), 19, "{}", dump(window));
        window.click(("sync-class", Class::Presets as usize), cx);
    });
    until(cx, handle, "点开是各台主机", |window, _| {
        label(window, "sync-on-presets-1") == "server"
    })
    .await;

    // 关掉预设这一类：两台上都关了
    let class = ("sync-page-class", Class::Presets as usize);
    in_window(cx, handle, |window, cx| window.click(class, cx));
    let state = app.clone();
    wait(cx, "本机关了预设的同步", move |cx| {
        store(&state, cx, |store| store.replica.class_on(Class::Presets)) == Some(false)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(class, cx));
    let state = app.clone();
    wait(cx, "又开了", move |cx| {
        store(&state, cx, |store| store.replica.class_on(Class::Presets)) == Some(true)
    })
    .await;

    // 在服务器的窗口里关了再打开：本机跟着关；它说重新打开了本机不收，拨开关的这台自己也打开
    let id = cx.update(|cx| store(&app, cx, |store| store.servers[0].id.clone()));
    let id = id.expect("名单里的服务器");
    app.update(cx, |app, cx| drop(app.connect(&id, cx)));
    let (state, key) = (app.clone(), id.clone());
    wait(cx, "连上服务器", move |cx| {
        (state.read(cx).machine(&key)).is_some_and(|machine| machine.live)
    })
    .await;
    for on in [false, true] {
        app.update(cx, |app, cx| app.set_sync(&id, Class::Notify, "", on, cx));
        let state = app.clone();
        wait(cx, "本机也跟着", move |cx| {
            store(&state, cx, |store| store.replica.class_on(Class::Notify)) == Some(on)
        })
        .await;
    }

    // 预设页：同步着的不用一台台复制；删之前写明别处也删
    open(Section::Presets, &ws, handle, cx).await;
    until(cx, handle, "预设页的「已同步」", |window, _| {
        shown(window, "sync-pill-presets")
    })
    .await;
    let gone = in_window(cx, handle, |window, _| {
        assert!(!shown(window, "preset-copy"), "{}", dump(window));
        (0..12usize).find(|at| shown(window, ("preset-delete", *at)))
    });
    let gone = gone.expect("没有能删的预设");
    in_window(cx, handle, |window, cx| {
        window.click(("preset-delete", gone), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
    wait(cx, "服务器上的也删了", |_| {
        !presets(&server).contains(&"审查".to_string())
    })
    .await;

    // 别的电脑换了外观，经服务器传来：这边跟着换
    let ops = json!({ "ops": [
        { "op": "set_look", "part": "theme", "fields": { "theme": "light" } },
    ] });
    server.kuai(&["api", "state.apply", &ops.to_string()]);
    let state = app.clone();
    wait(cx, "外观跟着换", move |cx| {
        state.read(cx).settings.theme == ThemeChoice::Light
    })
    .await;
    // 这边改的传过去
    app.update(cx, |app, cx| {
        app.update_settings(cx, |settings| settings.theme = ThemeChoice::Dark)
    });
    wait(cx, "这边改的传过去", |_| {
        let said: Value = serde_json::from_str(&server.kuai(&["api", "state.get", "{}"])).unwrap();
        said["look"]["theme"].get("theme") != Some(&json!("light"))
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 头一次对界面设置_和同步来的不一样_先用自己的_在同步页选(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    // 电脑版打开以前，别的电脑的设置已经传到了本机的常驻进程
    let set = |fields: Value| {
        let ops = json!({ "ops": [{ "op": "set_look", "part": "theme", "fields": fields }] });
        ui.kuai(&["api", "state.apply", &ops.to_string()]);
    };
    set(json!({ "theme": "light", "tab_width": 8 }));
    let mut settings = Ui::settings();
    settings.tab_width = 2;
    let (_, _, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;
    // 界面上的那份是先改的，存成没有问常驻进程：没存进去就改别的，会被它盖掉
    wait(cx, "本机的存进去了", |_| {
        let said: Value = serde_json::from_str(&ui.kuai(&["api", "state.get", "{}"])).unwrap();
        said["look"]["theme"] == json!({ "tab_width": 2 })
    })
    .await;
    cx.update(|cx| {
        let settings = &app.read(cx).settings;
        assert_eq!(settings.tab_width, 2);
        assert_ne!(settings.theme, ThemeChoice::Light, "没撞上的几项也先不动");
    });
    // 这一部分不参与，等着选
    let said: Value = serde_json::from_str(&ui.kuai(&["api", "sync.status", "{}"])).unwrap();
    assert_eq!(said["items"][0]["state"], "alone", "{said}");

    // 对过以后，存着的变了照样跟着换
    set(json!({ "theme": "light" }));
    let state = app.clone();
    wait(cx, "跟着换", move |cx| {
        state.read(cx).settings.theme == ThemeChoice::Light
    })
    .await;
    ui.finish(cx);
}
