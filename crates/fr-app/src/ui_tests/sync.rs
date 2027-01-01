//! 设置 ›「主机」「预设」：和另一台主机（[`Ui::server`]）真的共用着一份设置，选用在哪几台、删除和撤销各台一起变，
//! 电脑上的界面设置跟着换。

use fr_core::store::Store;
use fr_ui::app_state::AppState;
use fr_ui::mapping::Notice;
use fr_ui::settings::ThemeChoice;
use gpui_kit::App;
use serde_json::{Value, json};

use super::*;
use crate::manager::Section;
use crate::testkit::{Server, until};

/// 本机存着的状态。
fn store<T>(app: &Entity<AppState>, cx: &App, read: impl FnOnce(&Store) -> T) -> Option<T> {
    (app.read(cx).machine(LOCAL)).map(|machine| read(&machine.store))
}

/// `server` 上的预设「审查」：没有是 None，有是在不在它的菜单里。
fn review(server: &Server) -> Option<bool> {
    let listed: Value = serde_json::from_str(&server.kuai(&["preset", "list", "--json"])).unwrap();
    let mut all = listed["items"].as_array().unwrap().iter();
    let one = all.find(|one| one["name"] == "审查")?;
    Some(one["shown"] != json!(false))
}

fn open(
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
async fn 两台共用一份设置_预设选主机_删除能撤销_外观跟着换(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;

    // 只有本机：不提共用，请加入
    open(Section::Hosts, &ws, handle, cx);
    until(cx, handle, "请加入", |window, _| {
        ready(window, "hosts-join")
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "settings-scope"
    )));
    let add = ["preset", "add", "--name", "审查", "--command", "echo 1"];
    server.kuai(&add);
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);

    // 列出两台，左栏写几台共用；服务器上加的预设传来了
    until(cx, handle, "两台主机", |window, _| {
        shown(window, ("shared-host", 1usize)) && ready(window, "settings-scope")
    })
    .await;
    open(Section::Presets, &ws, handle, cx);
    let at =
        |window: &gpui_kit::Window| (0..12usize).find(|at| shown(window, ("preset-delete", *at)));
    until(cx, handle, "服务器上加的传来了", |window, _| {
        at(window).is_some()
    })
    .await;
    let index = in_window(cx, handle, |window, _| at(window)).unwrap();

    // 点名本机这一台：服务器上不列了
    let cell = |menu: &str| gpui_kit::SharedString::from(format!("preset-hosts-{index}{menu}"));
    in_window(cx, handle, |window, cx| window.click(cell(""), cx));
    until(cx, handle, "主机的菜单", |window, _| {
        ready(window, cell("-1"))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(cell("-1"), cx));
    wait(cx, "服务器上不列了", |_| {
        review(&server) == Some(false)
    })
    .await;
    // 再点上另一台：都点上了就是所有主机，菜单还开着
    until(cx, handle, "菜单还开着", |window, _| {
        ready(window, cell("-2"))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(cell("-2"), cx));
    let state = app.clone();
    wait(cx, "回到所有主机", move |cx| {
        store(&state, cx, |store| {
            let mut all = store.presets.iter().flatten();
            all.any(|one| one.name == "审查" && one.span.hosts().is_none())
        }) == Some(true)
    })
    .await;
    wait(cx, "服务器上又有了", |_| {
        review(&server) == Some(true)
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));

    // 删除不用确认，各台一起删；撤销又都有了
    in_window(cx, handle, |window, cx| {
        window.click(("preset-delete", index), cx)
    });
    wait(cx, "服务器上的也删了", |_| {
        review(&server).is_none()
    })
    .await;
    until(cx, handle, "撤销", settled("preset-undo")).await;
    in_window(cx, handle, |window, cx| window.click("preset-undo", cx));
    wait(cx, "服务器上又有了", |_| {
        review(&server) == Some(true)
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
async fn 头一次对界面设置_都改过的照各台共用的_别的并起来(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    // 电脑版打开以前，别的电脑的设置已经传到了本机的常驻进程
    let set = |fields: Value| {
        let ops = json!({ "ops": [{ "op": "set_look", "part": "general", "fields": fields }] });
        ui.kuai(&["api", "state.apply", &ops.to_string()]);
    };
    set(json!({ "merge_tool_cmd": "theirs" }));
    let mut settings = Ui::settings();
    (settings.merge_tool_cmd, settings.confirm_quit) = ("mine".into(), false);
    let (_, _, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;
    let state = app.clone();
    wait(cx, "照各台共用的", move |cx| {
        let settings = &state.read(cx).settings;
        settings.merge_tool_cmd == "theirs" && !settings.confirm_quit
    })
    .await;
    wait(cx, "这边改过的也给各台", |_| {
        let said: Value = serde_json::from_str(&ui.kuai(&["api", "state.get", "{}"])).unwrap();
        said["look"]["general"]["confirm_quit"] == json!(false)
    })
    .await;

    // 对过以后，存着的变了照样跟着换
    set(json!({ "merge_tool_cmd": "other", "confirm_quit": false }));
    let state = app.clone();
    wait(cx, "跟着换", move |cx| {
        state.read(cx).settings.merge_tool_cmd == "other"
    })
    .await;

    // 登录时自动启动：这台的启动项跟着改
    assert!(!fr_ui::autostart::enabled());
    for on in [true, false] {
        set(json!({ "merge_tool_cmd": "other", "confirm_quit": false, "start_at_login": on }));
        wait(cx, "启动项跟着改", move |_| {
            fr_ui::autostart::enabled() == on
        })
        .await;
    }
    ui.finish(cx);
}

/// 更新以后头一次打开：先连上的是还没换掉的旧常驻进程，它不认得新的几部分，不能报「保存失败」。要上一版的 kuaid：
/// `KUAID_OLD=<路径> cargo test -p fr-app 更新以后头一次打开 -- --ignored`。
#[gpui_kit::test]
#[ignore = "KUAID_OLD 指着上一版的 kuaid 时跑"]
async fn 更新以后头一次打开_设置交给换上的那个_不报错(
    cx: &mut TestAppContext,
) {
    let old = std::env::var_os("KUAID_OLD").expect("KUAID_OLD");
    let ui = Ui::new(cx);
    let home = ui.dir.join("kuaid-home");
    std::fs::create_dir_all(&home).unwrap();
    let out = std::process::Command::new(&old)
        .args(["api", "state.get", "{}"])
        .env("FR_KUAID_HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "旧的常驻进程没起来");

    let mut settings = Ui::settings();
    (settings.confirm_quit, settings.chat_font_size) = (false, Some(16));
    let (_, _, app) = ui.workspace(settings, cx);
    let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = told.clone();
    let _told = cx.update(|cx| {
        cx.subscribe(&app, move |_, notice: &Notice, _| {
            if let Notice::Warning(text) | Notice::Error(text) = notice {
                heard.borrow_mut().push(text.to_string());
            }
        })
    });
    wait(cx, "换上的那个存着这边的设置", |_| {
        let said = ui.try_kuai(&["api", "state.get", "{}"]);
        let said: Value = said.map_or(Value::Null, |said| serde_json::from_str(&said).unwrap());
        said["look"]["general"]["confirm_quit"] == json!(false)
            && said["look"]["chat"]["chat_font_size"] == json!(16)
    })
    .await;
    assert_eq!(*told.borrow(), Vec::<String>::new());
}
