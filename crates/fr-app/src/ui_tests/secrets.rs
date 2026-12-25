//! 主机的密码取自密钥来源（插件的 `[[secret]]`）：远程页的主机、窗口的 SSH 主机。

use fr_core::offers;
use fr_ui::app_state::AppState;
use gpui_kit::{App, ScrollDelta, Window, point, px};
use serde_json::{Value, json};

use super::plugins::install;
use super::*;
use crate::manager::Section;
use crate::testkit::find_label;

/// 来源 `box` 里两条：`db/admin`、`web/root`。
const VAULT: (&str, &str) = (
    r#"protocol = 4
name = "vault"
version = "1.0.0"
about = "x"
run = ["node", "main.js"]

[[secret]]
id = "box"
name = "密码盒"
"#,
    r#"
const { serve } = require("./kuai.js");
const names = ["db/admin", "web/root"];
serve({
  "secret.get": ({ name }) => ({ value: `pw-${name}` }),
  "secret.list": ({ query }) => ({ items: names.filter((name) => name.includes(query)).map((name) => ({ name })) }),
});
"#,
);

const PICK: (&str, usize) = ("plugin-secret-pick", 0);
const REF: (&str, usize) = ("plugin-secret-ref", 0);
const CLEAR: (&str, usize) = ("plugin-secret-clear", 0);

fn api(ui: &Ui, method: &str, params: Value) -> Value {
    serde_json::from_str(&ui.kuai(&["api", method, &params.to_string()])).unwrap()
}

/// 点「从 密码盒 获取…」，一打开就列着全部，搜出 `name` 那一条，用它。写全名字：没列出来的另有一行「按名称使用」。
async fn pick(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &'static str) {
    in_window(cx, handle, |window, cx| window.click(PICK, cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("secret-item", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.input(name, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("secret-item", 0usize)) && !shown(window, ("secret-item", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("secret-item", 0usize), cx);
        window.render_frame(cx);
        window.click("ok", cx);
    });
    cx.wait_for(handle, WAIT, |window, cx| {
        closed(window, cx) && shown(window, REF) && !shown(window, PICK)
    })
    .await;
}

/// 装上插件，等界面知道有这个来源。
async fn ready_vault(ui: &Ui, app: &Entity<AppState>, cx: &mut TestAppContext) {
    install(ui, "vault", VAULT);
    let state = app.clone();
    wait(cx, "插件的来源到了", move |cx: &App| {
        let machine = state.read(cx).ssh_machine(LOCAL).unwrap_or_default();
        !offers::of(&machine, "secret").is_empty()
    })
    .await;
}

#[gpui_kit::test]
async fn 远程页的主机_密码取自来源_存成引用_能清除(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let add = ["ssh", "host", "add", "数据库", "ops@127.0.0.1:1"];
    let id = ui.kuai(&[&add[..], &["--password-auth", "yes", "-q"]].concat());
    let id = id.trim().to_string();
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("ssh-card", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("ssh-card", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-detail-edit"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ssh-detail-edit", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("plugin-field", 0usize))
    })
    .await;
    // 没装这种插件：没有「从…获取」
    assert!(!in_window(cx, handle, |window, _| shown(window, PICK)));
    ready_vault(&ui, &app, cx).await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, PICK))
        .await;

    pick(cx, handle, "db/admin").await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    let refs = |ui: &Ui| api(ui, "ssh.secret.list", json!({}))["refs"][&id][""].clone();
    // 存好以后重新读一遍：写着引用，没改过
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, REF) && !ready(window, "host-save")
    })
    .await;
    assert_eq!(
        refs(&ui),
        json!({ "from": "vault/box", "name": "db/admin" })
    );

    // 换一条：搜出来就是它，回车就用
    in_window(cx, handle, |window, cx| window.click(REF, cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.input("web/root", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("secret-item", 0usize)) && !shown(window, ("secret-item", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    cx.wait_for(handle, WAIT, |window, cx| {
        closed(window, cx) && ready(window, "host-save")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    cx.wait_for(handle, WAIT, |window, _| !ready(window, "host-save"))
        .await;
    assert_eq!(refs(&ui)["name"], "web/root");

    // 清除：先不删，保存了才删
    in_window(cx, handle, |window, cx| window.click(CLEAR, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, REF) && ready(window, PICK) && ready(window, "host-save")
    })
    .await;
    assert!(refs(&ui).is_object());
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    cx.wait_for(handle, WAIT, |window, _| !ready(window, "host-save"))
        .await;
    let left = api(&ui, "ssh.secret.list", json!({}));
    assert_eq!(left["items"], json!([]), "{left}");

    // 点了「保存」还没存完接着改：后改的留着。存好以后重新读过一遍才写着没有
    cx.wait_for(handle, WAIT, |window, _| ready(window, PICK))
        .await;
    pick(cx, handle, "db/admin").await;
    in_window(cx, handle, |window, cx| {
        window.click("host-save", cx);
        click_label(window, "名称", cx);
        window.press("ctrl-a", cx);
        window.input("后改的", cx);
    });
    for _ in 0..100 {
        if refs(&ui).is_object() {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    assert!(refs(&ui).is_object());
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, REF) && ready(window, "host-save")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    cx.wait_for(handle, WAIT, |window, _| !ready(window, "host-save"))
        .await;
    let saved = cx.update(|cx| app.read(cx).ssh_host(LOCAL, &id).unwrap());
    assert_eq!(saved.name, "后改的");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 窗口的主机_密码取自来源_放弃修改_存成引用(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    ready_vault(&ui, &app, cx).await;
    let add = ["host", "add", "网站", "ops@127.0.0.1:1", "--password-auth"];
    let id = ui.kuai(&[&add[..], &["yes", "--auto-connect", "no", "-q"]].concat());
    let id = id.trim().to_string();
    let (state, one) = (app.clone(), id.clone());
    wait(cx, "名单到了", move |cx| {
        state.read(cx).settings.server(&one).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("host", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        (window.elements().iter())
            .any(|one| one.visible() && one.label().is_some_and(|label| *label == *"网站"))
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "网站", cx));
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(Section::Conn, window, cx))
    });
    // 密码那一格在窗口下边外面
    cx.wait_for(handle, WAIT, |window, _| shown(window, "server-disable"))
        .await;
    in_window(cx, handle, |window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-600.)));
        window.scroll("server-disable", down, cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, PICK))
        .await;
    pick(cx, handle, "web/root").await;
    // 放弃修改：回到没存的样子
    in_window(cx, handle, |window, cx| window.click("host-revert", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, REF) && ready(window, PICK) && !ready(window, "host-save")
    })
    .await;
    pick(cx, handle, "web/root").await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, REF) && !ready(window, "host-save")
    })
    .await;
    let saved = api(&ui, "host.secret.status", json!({ "host": id }));
    assert_eq!(saved["status"], "usable", "{saved}");
    assert_eq!(
        saved["from"],
        json!({ "from": "vault/box", "name": "web/root" })
    );
    ui.finish(cx);
}

/// 远程页那台主机的详情，到「编辑」能点为止。
async fn details(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("ssh-card", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("ssh-card", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-secret-show-"))
        .await;
}

#[gpui_kit::test]
async fn 远程页存着的密码_详情里显示和复制_表单里显示了不算改过(
    cx: &mut TestAppContext,
) {
    const SHOW: &str = "ssh-secret-show-";
    const EYE: (&str, usize) = ("plugin-secret-eye", 0);
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let add = ["ssh", "host", "add", "数据库", "ops@127.0.0.1:1"];
    let id = ui.kuai(&[&add[..], &["--password-auth", "yes", "-q"]].concat());
    let id = id.trim().to_string();
    api(
        &ui,
        "ssh.secret.set",
        json!({ "host": id, "secret": "pw of db" }),
    );
    details(cx, handle).await;
    let says = |window: &Window, text: &str| find_label(window, text).is_some();
    in_window(cx, handle, |window, _| {
        assert!(says(window, fr_front::remote::HIDDEN) && !says(window, "pw of db"));
    });

    // 「复制」不用先显示，复制了也不显示
    in_window(cx, handle, |window, cx| {
        window.click("ssh-secret-copy-", cx)
    });
    wait(cx, "复制好了", |cx| {
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        copied.as_deref() == Some("pw of db")
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| says(window, "pw of db")));
    // 「显示」再点一下是「隐藏」
    in_window(cx, handle, |window, cx| window.click(SHOW, cx));
    cx.wait_for(handle, WAIT, move |window, _| says(window, "pw of db"))
        .await;
    in_window(cx, handle, |window, cx| window.click(SHOW, cx));
    cx.wait_for(handle, WAIT, move |window, _| !says(window, "pw of db"))
        .await;

    // 编辑：读出来写进格子，没改过；接着改的在它后面
    in_window(cx, handle, |window, cx| window.click("ssh-detail-edit", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, EYE) && ready(window, CLEAR)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(EYE, cx));
    cx.wait_for(handle, WAIT, move |window, _| says(window, "隐藏"))
        .await;
    assert!(!in_window(cx, handle, |window, _| ready(
        window,
        "host-save"
    )));
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.press("end", cx);
        window.input("!", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-save"))
        .await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    cx.wait_for(handle, WAIT, |window, _| !ready(window, "host-save"))
        .await;
    in_window(cx, handle, |window, cx| window.click("form-back", cx));
    details(cx, handle).await;
    in_window(cx, handle, |window, cx| window.click(SHOW, cx));
    cx.wait_for(handle, WAIT, move |window, _| says(window, "pw of db!"))
        .await;
    ui.finish(cx);
}
