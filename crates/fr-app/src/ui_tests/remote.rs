//! 远程页：插件的连接方式（终端、文件、网页）、自动列出主机的来源。

use fr_core::offers;
use fr_ui::app_state::AppState;
use gpui_kit::App;

use super::plugins::install;
use super::*;
use crate::testkit::{click_label, find_label, until};

/// 连接方式 `box`（终端）、`disk`（文件，只能上传）、`panel`（网页），来源 `lab`（列一台 SSH 的、一台 `box` 的）。
/// 地址是 `down` 的都连不上。
const LINKS: (&str, &str) = (
    r#"protocol = 4
name = "links"
version = "1.0.0"
about = "x"
run = ["node", "main.js"]

[[connect]]
id = "box"
name = "控制台"
views = ["terminal"]
address = "{host}:{port}"
tunnel = ["host", "port"]

[[connect.field]]
id = "host"
label = "地址"
required = true
endpoint = true

[[connect.field]]
id = "port"
label = "端口"
kind = "number"
default = 23
endpoint = true

[[connect.field]]
id = "password"
label = "密码"
kind = "secret"

[[connect.field]]
id = "loud"
label = "显示密码"
kind = "bool"
advanced = true

[[connect]]
id = "disk"
name = "资料"
views = ["files"]
address = "{host}"

[[connect.field]]
id = "host"
label = "地址"
required = true

[[connect]]
id = "panel"
name = "面板"
views = ["web", "terminal"]
names = { web = "桌面" }
address = "{host}"

[[connect.field]]
id = "host"
label = "地址"
required = true

[[hosts]]
id = "lab"
name = "机房"

[[hosts.field]]
id = "tag"
label = "标签"
"#,
    r#"
const { askUser, fail, serve, webPage } = require("./kuai.js");
if (process.env.TARGET) {
  const { host, password } = JSON.parse(process.env.TARGET);
  if (host === "down") {
    console.error("对方没有应答");
    process.exit(1);
  }
  process.stdout.write(`到了 ${host} 密码 ${password ?? "无"}\r\n`);
  process.stdin.resume();
} else {
  const pages = new Map();
  const check = ({ host }) => {
    if (host === "down") throw fail("对方没有应答");
  };
  serve({
    "connect.test": async ({ values, by }) => {
      check(values);
      if (values.host === "ask") {
        const fields = [{ id: "code", label: "验证码" }];
        const { code } = await askUser(by, { title: "验证码", fields });
        return { message: `验证码 ${code}` };
      }
      return { message: `测到 ${values.host}` };
    },
    "connect.open": async ({ key, values, view }) => {
      if (view === "files") return check(values), { files: { root: "/", can: ["write"] } };
      if (view === "web") {
        check(values);
        const page = await webPage((_, res) => res.end("ok"));
        pages.set(key, page);
        return { web: page.web };
      }
      return { terminal: { argv: [process.execPath, __filename], env: { TARGET: JSON.stringify(values) } } };
    },
    "files.stat": ({ path }) => ({ name: path, dir: true }),
    "files.list": () => ({ entries: [{ name: "说明.txt", size: 3, mtime: 0 }] }),
    "hosts.list": ({ values }) => {
      if (values.tag === "坏") throw fail("清单读不到");
      return { hosts: [
        { id: "one", name: `一号${values.tag ?? ""}`, address: "10.0.0.1", state: "off" },
        { id: "two", name: "二号", connect: { id: "box", values: { host: "10.0.0.2" } } },
      ] };
    },
  }, { on: { "connect.close": ({ key }) => pages.get(key)?.close() } });
}
"#,
);

async fn open(
    ui: &Ui,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppState>, Entity<Workspace>) {
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(ui, "links", LINKS);
    cx.update(|cx| fr_webview::pretend(false, cx));
    let state = app.clone();
    wait(cx, "插件的功能点到了", move |cx| {
        let machine = state.read(cx).ssh_machine(LOCAL).unwrap_or_default();
        offers::of(&machine, "connect").len() == 3
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-add-host"))
        .await;
    (handle, app, ws)
}

fn label(window: &gpui_kit::Window, id: &'static str) -> String {
    let found = window.try_find(id).filter(|one| one.visible());
    (found.and_then(|one| one.label().map(|label| label.to_string()))).unwrap_or_default()
}

/// 添加主机页上叫 `name` 的连接方式是第几个。
fn way(window: &gpui_kit::Window, name: &str) -> Option<(&'static str, usize)> {
    named(window, "way-chip", name)
}

fn named(window: &gpui_kit::Window, id: &'static str, name: &str) -> Option<(&'static str, usize)> {
    (0..12usize).map(|at| (id, at)).find(|id| {
        let found = window.try_find(*id).filter(|one| one.visible());
        found.is_some_and(|one| one.label().is_some_and(|label| *label == *name))
    })
}

/// 自己加的主机。
fn hosts(ui: &Ui) -> Vec<serde_json::Value> {
    let text = ui.kuai(&["ssh", "host", "list", "--json"]);
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    let own = |one: &&serde_json::Value| one["source"].is_null();
    (all["items"].as_array().unwrap().iter().filter(own).cloned()).collect()
}

/// 点一个输入框，把里面的换成 `text`。
fn fill(window: &mut gpui_kit::Window, id: (&'static str, usize), text: &str, cx: &mut App) {
    window.click(id, cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

#[gpui_kit::test]
async fn 添加主机_选连接方式_测试_连不上改了再连_连上了转过去(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, app, _ws) = open(&ui, cx).await;
    in_window(cx, handle, |window, cx| window.click("ssh-add-host", cx));
    cx.wait_for(handle, WAIT, |window, _| way(window, "控制台").is_some())
        .await;
    // 在 SSH 的表单里写了地址，改选时带过去
    in_window(cx, handle, |window, cx| window.input("down", cx));
    in_window(cx, handle, |window, cx| {
        window.click(way(window, "控制台").unwrap(), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-test"))
        .await;

    // 测不通：写原因，没有存
    in_window(cx, handle, |window, cx| window.click("host-test", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "remote-form-state") == "连接失败"
    })
    .await;
    assert!(hosts(&ui).is_empty());
    // 连不上：先存着，取消就没了
    in_window(cx, handle, |window, cx| window.click("add-connect", cx));
    let state = app.clone();
    wait(cx, "先存下了", move |cx| {
        !state.read(cx).ssh_hosts(LOCAL).is_empty()
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "remote-form-state") == "连接失败" && ready(window, "add-connect")
    })
    .await;
    // 改了再测：通了，写插件说的
    in_window(cx, handle, |window, cx| {
        fill(window, ("plugin-field", 0), "10.0.0.9", cx)
    });
    in_window(cx, handle, |window, cx| window.click("host-test", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "remote-form-state") == "连接成功" && ready(window, "add-connect")
    })
    .await;
    // 连上了转到它的终端；密码存着，名单里没有
    in_window(cx, handle, |window, cx| {
        fill(window, ("plugin-field", 2), "hunter", cx)
    });
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "ssh-term-detail") && !shown(window, "add-connect")
    })
    .await;
    let list = hosts(&ui);
    assert_eq!(list.len(), 1, "{list:?}");
    assert!(!list[0].to_string().contains("hunter"), "{list:?}");
    let id = ui.kuai(&["session", "list", "-q"]);
    let screen = ui.kuai(&["session", "capture", id.trim()]);
    assert!(screen.contains("到了 10.0.0.9 密码 hunter"), "{screen}");
    ui.finish(cx);
}

/// 没存下的主机没有编号，途中要人填的写明是填着的哪一台。
#[gpui_kit::test]
async fn 测试连接途中要填的_写明是哪台(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, _app, _ws) = open(&ui, cx).await;
    in_window(cx, handle, |window, cx| window.click("ssh-add-host", cx));
    cx.wait_for(handle, WAIT, |window, _| way(window, "控制台").is_some())
        .await;
    in_window(cx, handle, |window, cx| {
        window.click(way(window, "控制台").unwrap(), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-test"))
        .await;
    in_window(cx, handle, |window, cx| {
        fill(window, ("plugin-field", 0), "ask", cx)
    });
    // 没填名称的写地址，填了的写名称
    for (name, who) in [(None, "ask"), (Some("机柜三"), "机柜三")] {
        in_window(cx, handle, |window, cx| {
            if let Some(name) = name {
                click_label(window, "名称", cx);
                window.input(name, cx);
            }
        });
        in_window(cx, handle, |window, cx| window.click("host-test", cx));
        until(cx, handle, "问验证码，写着是哪台", |window, _| {
            label(window, "plugin-ask-who") == format!("{who} · 插件 links")
        })
        .await;
        in_window(cx, handle, |window, cx| {
            let field = crate::testkit::find_in(window, "plugin-ask", ("plugin-field", 0usize));
            assert!(field.is_some());
            window.input("1234", cx);
            window.press("enter", cx);
        });
        until(cx, handle, "连接成功", |window, _| {
            !shown(window, "plugin-ask") && label(window, "remote-form-state") == "连接成功"
        })
        .await;
    }
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 编辑插件连的主机_存着的密码不动_插件停用了打不开(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, app, _ws) = open(&ui, cx).await;
    let add = ["ssh", "host", "add", "交换机", "--connect", "links/box"];
    ui.kuai(&[&add[..], &["--with", "host=10.0.0.5"]].concat());
    let state = app.clone();
    wait(cx, "名单到了", move |cx| {
        !state.read(cx).ssh_hosts(LOCAL).is_empty()
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| {
        named(window, "ssh-card", "交换机").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(named(window, "ssh-card", "交换机").unwrap(), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-detail-edit"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ssh-detail-edit", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "form-terminal"))
        .await;
    // 没改过不能存；改了要先存才能打开
    assert!(!in_window(cx, handle, |window, _| ready(
        window,
        "host-save"
    )));
    in_window(cx, handle, |window, cx| {
        fill(window, ("plugin-field", 0), "10.0.0.6", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "host-save") && !ready(window, "form-terminal")
    })
    .await;
    // 没存就走：先问，取消了还在这页
    in_window(cx, handle, |window, cx| window.click("form-back", cx));
    until(cx, handle, "问要不要放弃", settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("cancel", cx));
    until(cx, handle, "还在这页", |window, cx| {
        closed(window, cx) && ready(window, "host-save")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("host-save", cx));
    let state = app.clone();
    wait(cx, "存好了", move |cx| {
        let hosts = state.read(cx).ssh_hosts(LOCAL);
        let connect = hosts[0].connect.as_ref().unwrap();
        connect.address == "10.0.0.6:23" || connect.address == "10.0.0.6"
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| {
        !ready(window, "host-save") && ready(window, "form-terminal")
    })
    .await;

    // 停用了：盖住，写要哪个插件；启用了接着改
    ui.kuai(&["plugin", "disable", "links"]);
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "ssh-cover-title") == "无法编辑 交换机" && ready(window, "ssh-lack-mend")
    })
    .await;
    ui.kuai(&["plugin", "enable", "links", "-y"]);
    cx.wait_for(handle, WAIT, |window, _| ready(window, "form-terminal"))
        .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 自动列出的主机_按来源分段_改设置重新列_另存一份(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, app, _ws) = open(&ui, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        named(window, "ssh-card", "一号").is_some() && named(window, "ssh-card", "二号").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(named(window, "ssh-tree-source", "机房").unwrap(), cx)
    });
    // 改来源的设置：马上再列一次
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "ssh-source-settings")
    })
    .await;
    let set = |tag: &'static str| {
        move |window: &mut gpui_kit::Window, cx: &mut App| {
            fill(window, ("plugin-field", 0), tag, cx);
        }
    };
    in_window(cx, handle, |window, cx| {
        window.click("ssh-source-settings", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, set("甲"));
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, cx| {
        closed(window, cx) && named(window, "ssh-card", "一号甲").is_some()
    })
    .await;
    // 没列成：写原因，上次列的还在
    in_window(cx, handle, |window, cx| {
        window.click("ssh-source-settings", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, set("坏"));
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, cx| {
        closed(window, cx) && label(window, "ssh-source-trouble").contains("清单读不到")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| {
        named(window, "ssh-card", "一号甲").is_some()
    }));

    // 另存：成了自己的，能编辑
    in_window(cx, handle, |window, cx| {
        window.click(named(window, "ssh-card", "二号").unwrap(), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-detail-keep"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "ssh-detail-edit"
    )));
    in_window(cx, handle, |window, cx| window.click("ssh-detail-keep", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    let state = app.clone();
    wait(cx, "另存好了", move |cx| {
        let hosts = state.read(cx).ssh_hosts(LOCAL);
        hosts.len() == 1 && hosts[0].name == "二号" && hosts[0].connect.is_some()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 打开文件和网页_做不了的不给_顶栏上换视图(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, app, _ws) = open(&ui, cx).await;
    for (name, way, host) in [
        ("资料库", "links/disk", "host=a"),
        ("前台", "links/panel", "host=b"),
        ("关着的", "links/panel", "host=down"),
    ] {
        ui.kuai(&["ssh", "host", "add", name, "--connect", way, "--with", host]);
    }
    let state = app.clone();
    wait(cx, "名单到了", move |cx| {
        state.read(cx).ssh_hosts(LOCAL).len() == 3
    })
    .await;
    let open = |name: &'static str| {
        move |window: &mut gpui_kit::Window, cx: &mut App| {
            window.click("ssh-new", cx);
            window.render_frame(cx);
            window.click(named(window, "ssh-card", name).unwrap(), cx);
        }
    };
    let go = |window: &mut gpui_kit::Window, cx: &mut App| window.click("ssh-detail-go", cx);

    // 文件：能上传，不能新建文件夹
    cx.wait_for(handle, WAIT, |window, _| {
        named(window, "ssh-card", "资料库").is_some()
    })
    .await;
    in_window(cx, handle, open("资料库"));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-detail-go"))
        .await;
    in_window(cx, handle, go);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("files-up", 1usize)) && !shown(window, ("files-mkdir", 1usize))
    })
    .await;

    // 网页：没有内嵌浏览器时写一句、给「在浏览器中打开」；换到终端
    in_window(cx, handle, open("前台"));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ssh-detail-go"))
        .await;
    in_window(cx, handle, go);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "ssh-mode-web") && shown(window, "web-view")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("ssh-mode-term", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "web-view") && !shown(window, "ssh-cover-title")
    })
    .await;

    // 断着时关不了：说没连着，左栏那一行还在
    let rows = |window: &gpui_kit::Window| {
        let all = 0..9usize;
        all.filter(|at| shown(window, ("ssh-term", *at)))
            .collect::<Vec<_>>()
    };
    let before = in_window(cx, handle, |window, _| rows(window));
    let one = *before.first().expect("左栏有终端");
    in_window(cx, handle, |window, cx| {
        // × 停在那一行上才有
        let at = window.find(("ssh-term", one)).bounds().center();
        window.pointer_move(at, None, cx);
    });
    until(cx, handle, "左栏的 ×", |window, _| {
        shown(window, ("ssh-end", one))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        crate::testkit::cut(&app, cx);
        window.click(("ssh-end", one), cx);
    });
    until(cx, handle, "说没连着", |window, _| {
        shown(window, "notification")
    })
    .await;
    ui.local_ready(&app, cx).await;
    until(cx, handle, "连回来那一行还在", |window, _| {
        rows(window) == before && ready(window, "ssh-new")
    })
    .await;
    // 收起的提示往下滑过「连接」，全透明了还占着位置：等它真的没了
    in_window(cx, handle, |window, cx| {
        gpui_kit::component::WindowExt::clear_notifications(window, cx)
    });
    until(cx, handle, "提示收起", |window, _| {
        window.try_find("notification").is_none()
    })
    .await;

    // 连不上：写原因，能重试
    in_window(cx, handle, open("关着的"));
    until(cx, handle, "那台的说明", |window, _| {
        ready(window, "ssh-detail-go")
    })
    .await;
    in_window(cx, handle, go);
    until(cx, handle, "写着原因", |window, _| {
        label(window, "ssh-cover-title") == "无法连接 关着的" && ready(window, "ssh-view-retry")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 按连接方式筛选_系统标志能手动选(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, app, _ws) = open(&ui, cx).await;
    ui.kuai(&["ssh", "host", "add", "数据库", "ops@10.0.0.6"]);
    let state = app.clone();
    wait(cx, "名单到了", move |cx| {
        state.read(cx).ssh_hosts(LOCAL).len() == 1
    })
    .await;
    let add = ["ssh", "host", "add", "交换机", "--connect", "links/box"];
    ui.kuai(&[&add[..], &["--with", "host=10.0.0.5"]].concat());
    until(cx, handle, "筛选出来了", |window, _| {
        shown(window, ("ssh-way", 2usize))
    })
    .await;
    let cards = |window: &gpui_kit::Window| -> Vec<String> {
        let found = (0..6usize).filter_map(|at| window.try_find(("ssh-card", at)));
        (found.filter(|one| one.visible()))
            .filter_map(|one| one.label().map(|label| label.to_string()))
            .collect()
    };
    in_window(cx, handle, |window, cx| {
        let tab = |at: usize| {
            let found = window.try_find(("ssh-way", at)).unwrap();
            found.label().unwrap().to_string()
        };
        assert_eq!([tab(0), tab(1), tab(2)], ["全部", "SSH", "控制台"]);
        window.click(("ssh-way", 2usize), cx);
    });
    // 插件列出来的「二号」也是这样连的
    until(cx, handle, "只剩控制台的", |window, _| {
        let cards = cards(window);
        cards.contains(&"交换机".into()) && !cards.contains(&"数据库".into())
    })
    .await;

    // 插件连的认不出系统：手动选一个
    in_window(cx, handle, |window, cx| {
        window.click(named(window, "ssh-card", "交换机").unwrap(), cx)
    });
    until(cx, handle, "详情", |window, _| {
        ready(window, "ssh-detail-system")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("ssh-detail-system", cx)
    });
    until(cx, handle, "菜单", |window, _| {
        find_label(window, "Ubuntu").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "Ubuntu", cx));
    let state = app.clone();
    wait(cx, "记下了", move |cx| {
        let hosts = state.read(cx).ssh_hosts(LOCAL);
        (hosts.iter()).any(|host| host.name == "交换机" && host.mark.as_deref() == Some("ubuntu"))
    })
    .await;
    ui.finish(cx);
}
